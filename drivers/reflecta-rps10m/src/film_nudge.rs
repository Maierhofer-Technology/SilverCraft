//! Guarded fine positioning relative to the loaded film strip.

use std::io;

use crate::{
    acquisition::{wait_until_ready, write_command_data},
    film_transport::{FilmDirection, FilmTransportError, read_film_status, require_loaded_status},
    transport::{IdentifiedScanner, Transport},
};

pub use crate::protocol::film_nudge::{MAX_NUDGE_STEPS, NOMINAL_STEP_MM};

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
        self.nudge_steps(direction, steps, None)
    }

    /// Check the caller's expected index in this claim immediately before moving.
    pub fn nudge_from(
        self,
        expected_index: u8,
        direction: FilmDirection,
        steps: u8,
    ) -> Result<NudgeReceipt, FilmTransportError> {
        self.nudge_steps(direction, steps, Some(expected_index))
    }

    fn nudge_steps(
        self,
        direction: FilmDirection,
        steps: u8,
        expected_index: Option<u8>,
    ) -> Result<NudgeReceipt, FilmTransportError> {
        require_step_count(steps).map_err(FilmTransportError::MovementNotRequested)?;
        let mut session = self
            .into_scan_transport()
            .map_err(FilmTransportError::MovementNotRequested)?;
        let receipt = nudge_loaded_strip(&mut session, direction, steps, expected_index)?;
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

pub(crate) fn require_step_count(steps: u8) -> io::Result<()> {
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
    expected_index: Option<u8>,
) -> Result<NudgeReceipt, FilmTransportError> {
    use FilmTransportError::MovementNotRequested;
    require_step_count(steps).map_err(MovementNotRequested)?;
    wait_until_ready(usb).map_err(MovementNotRequested)?;
    let before = read_film_status(usb).map_err(MovementNotRequested)?;
    require_loaded_status(&before).map_err(MovementNotRequested)?;
    crate::film_transport::check_automatic_step(&before, expected_index)
        .map_err(MovementNotRequested)?;
    if let Some(expected) = expected_index
        && before[2] != expected
    {
        return Err(MovementNotRequested(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Expected strip index {expected}, received {}. Inspect the film position.",
                before[2]
            ),
        )));
    }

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
                let receipt = nudge_loaded_strip(&mut usb, direction, steps, None).unwrap();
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
    fn automatic_correction_stops_at_possible_end() {
        let mut usb = Fixture::new();
        usb.replies = [[0, 0, 5, 0, 30, 0, 0x35, 0]; 2].into();
        assert!(matches!(
            nudge_loaded_strip(&mut usb, FilmDirection::Next, 1, Some(5)),
            Err(FilmTransportError::MovementNotRequested(_))
        ));
        assert_eq!(usb.commands, [READY.to_vec(), STATUS.to_vec()]);
    }

    #[test]
    fn guarded_nudge_checks_the_index_immediately_before_one_command() {
        for (direction, selector) in [(FilmDirection::Next, 0), (FilmDirection::Previous, 1)] {
            for steps in [1, 8, 255] {
                let mut usb = Fixture::new();
                let loaded = [0, 0, 0, 1, 30, 0, 0x0d, 0x17];
                usb.replies = [loaded; 2].into();
                let receipt = nudge_loaded_strip(&mut usb, direction, steps, Some(0)).unwrap();
                assert_eq!(receipt.status_before, loaded);
                assert_eq!(receipt.status_after, loaded);
                assert_eq!(
                    usb.commands,
                    [
                        READY.to_vec(),
                        STATUS.to_vec(),
                        vec![0xd1, 0, 0, 0, 4, 0, selector, steps, 0, 0],
                        READY.to_vec(),
                        STATUS.to_vec()
                    ]
                );
            }
        }
        let mut usb = Fixture::new();
        assert!(matches!(
            nudge_loaded_strip(&mut usb, FilmDirection::Next, 0, Some(0)),
            Err(FilmTransportError::MovementNotRequested(_))
        ));
        assert!(usb.commands.is_empty());
        for (raw, expected) in [
            (LOADED, 1),
            (crate::worker::MOUNTED_STATUS, 0),
            (crate::worker::STARTUP_STATUS, 0),
        ] {
            let mut usb = Fixture::new();
            usb.replies[0] = raw;
            assert!(matches!(
                nudge_loaded_strip(&mut usb, FilmDirection::Next, 8, Some(expected)),
                Err(FilmTransportError::MovementNotRequested(_))
            ));
            assert_eq!(usb.commands, [READY, STATUS]);
        }
    }

    #[test]
    fn guarded_nudge_does_not_repeat_an_uncertain_command() {
        for (disconnected, after) in [
            (true, LOADED),
            (false, [0, 0, 1, 1, 30, 0, 0x0d, 1]),
            (false, crate::worker::EMPTY_STATUS),
        ] {
            let mut usb = Fixture::new();
            usb.fail_after_payload = disconnected;
            usb.replies[1] = after;
            assert!(matches!(
                nudge_loaded_strip(&mut usb, FilmDirection::Next, 8, Some(0)),
                Err(FilmTransportError::MovementUnconfirmed { .. })
            ));
            assert_eq!(usb.commands.iter().filter(|cmd| cmd[0] == 0xd1).count(), 1);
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
    fn rejects_non_strip_gates_before_sending_a_movement_request() {
        for status in [
            crate::worker::LEFT_EXIT_STATUS,
            crate::worker::MOUNTED_STATUS,
            crate::worker::MOUNTED_AFTER_SCAN_STATUS,
            crate::worker::EMPTY_STATUS,
            crate::worker::EMPTY_AFTER_SCAN_STATUS,
        ] {
            for direction in [FilmDirection::Next, FilmDirection::Previous] {
                let mut usb = Fixture::new();
                usb.replies[0] = status;
                assert!(matches!(
                    nudge_loaded_strip(&mut usb, direction, 1, None),
                    Err(FilmTransportError::MovementNotRequested(_)),
                ));
                assert_eq!(usb.commands, [READY, STATUS]);
            }
        }
    }

    #[test]
    fn uncertain_results_never_resend_motion() {
        for (fail_after_payload, new_index) in [(true, 0), (false, 1)] {
            let mut usb = Fixture::new();
            usb.fail_after_payload = fail_after_payload;
            usb.replies[1][2] = new_index;
            assert!(matches!(
                nudge_loaded_strip(&mut usb, FilmDirection::Previous, 8, None),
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
