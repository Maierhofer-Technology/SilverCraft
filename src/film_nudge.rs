//! Guarded fine positioning relative to the loaded film strip.

use std::io;

use crate::{
    acquisition::{wait_until_ready, write_command_data},
    film_transport::{FilmDirection, FilmTransportError, read_film_status, require_loaded_status},
    transport::{IdentifiedScanner, Transport},
};

/// Nominal mechanical travel requested by one motor step, in millimeters.
pub const NOMINAL_STEP_MM: f64 = 25.4 / 240.0;
/// Largest nonzero count representable by one fine-positioning request.
pub const MAX_NUDGE_STEPS: u8 = u8::MAX;

/// The scanner acknowledged the requested steps and reported the same loaded
/// strip index. Check the physical placement before requesting another move.
#[derive(Debug, Eq, PartialEq)]
pub struct NudgeReceipt {
    pub direction: FilmDirection,
    pub steps: u8,
    pub status_before: [u8; 8],
    pub status_after: [u8; 8],
}

impl IdentifiedScanner {
    /// Request one nominal fine-positioning step without changing the focus
    /// settings or selecting another film index.
    pub fn nudge_film(self, direction: FilmDirection) -> Result<NudgeReceipt, FilmTransportError> {
        self.nudge_film_steps(direction, 1)
    }

    /// Request a nonzero number of fine-positioning steps in a single command.
    /// The caller checks clearance at the loaded strip's ends.
    pub fn nudge_film_steps(
        self,
        direction: FilmDirection,
        steps: u8,
    ) -> Result<NudgeReceipt, FilmTransportError> {
        require_step_count(steps).map_err(FilmTransportError::MovementNotRequested)?;
        let mut session = self
            .into_scan_transport()
            .map_err(FilmTransportError::MovementNotRequested)?;
        let receipt = nudge_loaded_strip(&mut session, direction, steps)?;
        session
            .release()
            .map_err(|cause| FilmTransportError::MovementUnconfirmed {
                direction,
                status_before: receipt.status_before,
                cause,
            })?;
        Ok(receipt)
    }
}

fn require_step_count(steps: u8) -> io::Result<()> {
    if steps > 0 {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("Choose a fine-positioning count from 1 to {MAX_NUDGE_STEPS}."),
    ))
}

fn nudge_loaded_strip(
    usb: &mut impl Transport,
    direction: FilmDirection,
    steps: u8,
) -> Result<NudgeReceipt, FilmTransportError> {
    use FilmTransportError::MovementNotRequested;
    wait_until_ready(usb).map_err(MovementNotRequested)?;
    let before = read_film_status(usb).map_err(MovementNotRequested)?;
    require_loaded_status(&before).map_err(MovementNotRequested)?;

    let uncertain = |cause| FilmTransportError::MovementUnconfirmed {
        direction,
        status_before: before,
        cause,
    };
    let selector = match direction {
        FilmDirection::Next => 0x00,
        FilmDirection::Previous => 0x01,
    };
    write_command_data(usb, 0xd1, &[selector, steps, 0, 0]).map_err(uncertain)?;
    wait_until_ready(usb).map_err(uncertain)?;
    let after = read_film_status(usb).map_err(uncertain)?;
    require_loaded_status(&after).map_err(uncertain)?;
    if after[2] != before[2] {
        return Err(uncertain(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "The relative strip index changed after fine positioning. New status {after:02x?}."
            ),
        )));
    }

    Ok(NudgeReceipt {
        direction,
        steps,
        status_before: before,
        status_after: after,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::VecDeque, time::Duration};

    const LOADED: [u8; 8] = [0, 0, 0, 14, 30, 0, 0x0d, 1];
    const READY: [u8; 6] = [0; 6];
    const STATUS: [u8; 6] = [0xdd, 0, 0, 0, 8, 0];

    struct Fixture {
        statuses: VecDeque<u8>,
        replies: VecDeque<[u8; 8]>,
        commands: Vec<Vec<u8>>,
        fail_after_payload: bool,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                statuses: [0, 1, 0, 0, 0, 0, 1, 0].into(),
                replies: [LOADED; 2].into(),
                commands: Vec::new(),
                fail_after_payload: false,
            }
        }
    }

    impl Transport for Fixture {
        fn write_register(&mut self, request: u8, register: u16, data: &[u8]) -> io::Result<()> {
            if (request, register, data) == (0x0c, 0x88, &[0xe0][..]) {
                self.commands.push(Vec::new());
            }
            if (request, register) == (0x0c, 0x85) {
                self.commands.last_mut().unwrap().extend_from_slice(data);
            }
            Ok(())
        }

        fn read_status(&mut self, _timeout: Duration) -> io::Result<u8> {
            if self.fail_after_payload && self.commands.last().is_some_and(|cmd| cmd.len() == 10) {
                return Err(io::Error::other("USB disconnected"));
            }
            Ok(self.statuses.pop_front().expect("unexpected status read"))
        }

        fn read_bulk(&mut self, length: usize) -> io::Result<Vec<u8>> {
            assert_eq!(length, 8);
            Ok(self
                .replies
                .pop_front()
                .expect("unexpected film status")
                .to_vec())
        }
    }

    #[test]
    fn both_directions_send_one_command_with_the_requested_count() {
        for (direction, selector) in [(FilmDirection::Next, 0), (FilmDirection::Previous, 1)] {
            for steps in [1, 8, 170, 255] {
                let mut usb = Fixture::new();
                let receipt = nudge_loaded_strip(&mut usb, direction, steps).unwrap();
                assert_eq!(
                    receipt,
                    NudgeReceipt {
                        direction,
                        steps,
                        status_before: LOADED,
                        status_after: LOADED,
                    }
                );
                assert_eq!(
                    usb.commands,
                    [
                        READY.to_vec(),
                        STATUS.to_vec(),
                        vec![0xd1, 0, 0, 0, 4, 0, selector, steps, 0, 0],
                        READY.to_vec(),
                        STATUS.to_vec(),
                    ]
                );
                assert!(usb.statuses.is_empty());
                assert!(usb.replies.is_empty());
            }
        }
    }

    #[test]
    fn rejects_zero_as_a_step_count() {
        assert_eq!(
            require_step_count(0).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(require_step_count(MAX_NUDGE_STEPS).is_ok());
    }

    #[test]
    fn rejects_the_empty_gate_before_sending_a_movement_request() {
        let mut usb = Fixture::new();
        usb.replies[0] = [0, 0, 0xe1, 3, 0, 0, 8, 0];
        assert!(matches!(
            nudge_loaded_strip(&mut usb, FilmDirection::Next, 1),
            Err(FilmTransportError::MovementNotRequested(_)),
        ));
        assert_eq!(usb.commands, [READY, STATUS]);
    }

    #[test]
    fn uncertain_results_never_resend_motion() {
        for (fail_after_payload, new_index) in [(true, 0), (false, 1)] {
            let mut usb = Fixture::new();
            usb.fail_after_payload = fail_after_payload;
            usb.replies[1][2] = new_index;
            assert!(matches!(
                nudge_loaded_strip(&mut usb, FilmDirection::Previous, 8),
                Err(FilmTransportError::MovementUnconfirmed {
                    direction: FilmDirection::Previous,
                    status_before: LOADED,
                    ..
                }),
            ));
            assert_eq!(usb.commands.iter().filter(|cmd| cmd[0] == 0xd1).count(), 1);
        }
    }
}
