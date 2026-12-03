//! Film transport relative to the loaded strip index on the measured bridge.
use std::{error::Error, fmt, io};

use crate::{
    acquisition::{read_command_data, wait_until_ready, write_command_data},
    transport::{IdentifiedScanner, Transport},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FilmDirection {
    Next,
    Previous,
}

impl FilmDirection {
    fn target_index(self, index: u8) -> Option<u8> {
        match self {
            Self::Next => index.checked_add(1),
            Self::Previous => index.checked_sub(1),
        }
    }
}

/// The device acknowledged the request and became ready. Inspect the film gate
/// to establish which image is centered. Both readings are raw eight-byte DD data.
#[derive(Debug, Eq, PartialEq)]
pub struct TransportReceipt {
    pub direction: FilmDirection,
    pub status_before: [u8; 8],
    pub status_after: [u8; 8],
}

impl TransportReceipt {
    /// Whether the strip remained loaded and reported the neighboring index.
    /// The frame at the gate still requires optical confirmation.
    pub fn expected_index_reported(&self) -> bool {
        require_loaded_status(&self.status_after).is_ok()
            && self.direction.target_index(self.status_before[2]) == Some(self.status_after[2])
    }
}

#[derive(Debug)]
pub enum FilmTransportError {
    MovementNotRequested(io::Error),
    /// A USB failure can occur after the scanner has started moving the film.
    MovementUnconfirmed {
        direction: FilmDirection,
        status_before: [u8; 8],
        cause: io::Error,
    },
}

impl fmt::Display for FilmTransportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MovementNotRequested(error) => {
                write!(formatter, "No movement request sent. {error}")
            }
            Self::MovementUnconfirmed {
                direction,
                status_before,
                cause,
            } => write!(
                formatter,
                "{direction:?} request may have moved film. Prior status {status_before:02x?}. Inspect the gate before another request. {cause}"
            ),
        }
    }
}
impl Error for FilmTransportError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(match self {
            Self::MovementNotRequested(error) => error,
            Self::MovementUnconfirmed { cause, .. } => cause,
        })
    }
}

impl IdentifiedScanner {
    /// Read one DD status on the identified family. Does not initialize or move film.
    pub fn film_status(self) -> io::Result<[u8; 8]> {
        read_film_status(&mut self.into_scan_transport()?)
    }

    /// Issue one operator-selected movement and consume the current USB claim.
    /// Verify the actual frame and position at the physical gate after every request.
    pub fn move_film(
        self,
        direction: FilmDirection,
    ) -> Result<TransportReceipt, FilmTransportError> {
        let mut session = self
            .into_scan_transport()
            .map_err(FilmTransportError::MovementNotRequested)?;
        move_strip(&mut session, direction)
    }
}

pub(crate) fn read_film_status(usb: &mut impl Transport) -> io::Result<[u8; 8]> {
    read_command_data(usb, [0xdd, 0, 0, 0, 8, 0], 8)?
        .try_into()
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Expected eight film status bytes",
            )
        })
}

const LEFT_EXIT: [u8; 8] = [0, 0, 0xe1, 3, 0, 0, 8, 0];

pub(crate) fn require_scan_status(status: &[u8; 8]) -> io::Result<()> {
    if *status == LEFT_EXIT {
        return Ok(()); // A physical acquisition succeeded at this gate position.
    }
    require_loaded_status(status)
}

pub(crate) fn require_loaded_status(status: &[u8; 8]) -> io::Result<()> {
    // The third byte is a relative index. The focus can change while the film
    // remains still. The loaded reference reported a maximum focus of 30.
    // Bits 0 and 2 indicate medium and strip carrier. The other
    // observed bits change independently as the strip moves through the gate.
    if matches!(status, [0, 0, _, focus, 30, 0, flags, 0 | 1] if *focus <= 30 && flags & !0x38 == 0x05)
    {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        format!(
            "Film status {status:02x?} differs from the measured loaded strip profile. Check the film gate."
        ),
    ))
}

fn check_start(status: &[u8; 8], direction: FilmDirection) -> io::Result<()> {
    require_loaded_status(status)?;
    if direction.target_index(status[2]).is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "Relative strip index {} has no {direction:?} index.",
                status[2]
            ),
        ));
    }
    Ok(())
}

fn move_strip(
    usb: &mut impl Transport,
    direction: FilmDirection,
) -> Result<TransportReceipt, FilmTransportError> {
    use FilmTransportError::MovementNotRequested;
    let initial = read_film_status(usb).map_err(MovementNotRequested)?;
    check_start(&initial, direction).map_err(MovementNotRequested)?;
    // The measured preparation command sets absolute focus. Preserve a valid
    // existing setting, or use the reference default after a newly loaded strip reports zero.
    let focus = initial[3].max(1);
    write_command_data(usb, 0xd1, &[0x10, focus, 0, 0]).map_err(MovementNotRequested)?;
    wait_until_ready(usb).map_err(MovementNotRequested)?;
    let before = read_film_status(usb).map_err(MovementNotRequested)?;
    check_start(&before, direction).map_err(MovementNotRequested)?;
    let unconfirmed = |cause| FilmTransportError::MovementUnconfirmed {
        direction,
        status_before: before,
        cause,
    };
    let payload = match direction {
        FilmDirection::Next => [0x04, 0x01, 0, 0],
        FilmDirection::Previous => [0x05, 0x01, 0, 0x01],
    };
    write_command_data(usb, 0xd1, &payload).map_err(unconfirmed)?;
    wait_until_ready(usb).map_err(unconfirmed)?;
    let after = read_film_status(usb).map_err(unconfirmed)?;
    Ok(TransportReceipt {
        direction,
        status_before: before,
        status_after: after,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::VecDeque, time::Duration};

    const INSERTED_STRIP: [u8; 8] = [0, 0, 0, 0, 0x1e, 0, 0x0d, 1];
    struct Fake {
        readings: VecDeque<[u8; 8]>,
        statuses: VecDeque<u8>,
        commands: Vec<Vec<u8>>,
        disconnect_after_motion: bool,
    }
    impl Fake {
        fn new() -> Self {
            Self {
                readings: [INSERTED_STRIP; 3].into(),
                statuses: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0].into(),
                commands: Vec::new(),
                disconnect_after_motion: false,
            }
        }
        fn motion_count(&self) -> usize {
            self.commands
                .iter()
                .filter(|cmd| {
                    matches!(
                        cmd.as_slice(),
                        [0xd1, 0, 0, 0, 4, 0, 4, 1, 0, 0] | [0xd1, 0, 0, 0, 4, 0, 5, 1, 0, 1]
                    )
                })
                .count()
        }
    }
    impl Transport for Fake {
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
            if self.disconnect_after_motion && self.motion_count() > 0 {
                return Err(io::Error::other("USB disconnected"));
            }
            Ok(self.statuses.pop_front().expect("unexpected status read"))
        }
        fn read_bulk(&mut self, length: usize) -> io::Result<Vec<u8>> {
            assert_eq!(length, 8);
            Ok(self
                .readings
                .pop_front()
                .expect("unexpected film status read")
                .to_vec())
        }
    }
    #[test]
    fn read_only_status_sends_only_dd() {
        let mut usb = Fake::new();
        assert_eq!(read_film_status(&mut usb).unwrap(), INSERTED_STRIP);
        assert_eq!(usb.commands, [[0xdd, 0, 0, 0, 8, 0]]);
    }
    #[test]
    fn one_acknowledged_next_request_can_leave_status_unchanged() {
        let mut usb = Fake::new();
        usb.statuses.insert(9, 8);
        assert_eq!(
            move_strip(&mut usb, FilmDirection::Next).unwrap(),
            TransportReceipt {
                direction: FilmDirection::Next,
                status_before: INSERTED_STRIP,
                status_after: INSERTED_STRIP
            }
        );
        assert_eq!(usb.motion_count(), 1);
        assert_eq!(
            usb.commands.iter().map(|cmd| cmd[0]).collect::<Vec<_>>(),
            [0xdd, 0xd1, 0, 0xdd, 0xd1, 0, 0, 0xdd]
        );
        assert!(usb.statuses.is_empty());
        assert!(usb.readings.is_empty());
    }
    #[test]
    fn transport_preparation_preserves_nonzero_focus_and_defaults_unset_focus_to_one() {
        for (current, expected) in [(0, 1), (15, 15), (30, 30)] {
            let mut usb = Fake::new();
            usb.readings[0][3] = current;
            move_strip(&mut usb, FilmDirection::Next).unwrap();
            assert_eq!(usb.commands[1], [0xd1, 0, 0, 0, 4, 0, 0x10, expected, 0, 0]);
        }
    }
    #[test]
    fn opposite_request_uses_measured_four_parameter_bytes_once() {
        let mut usb = Fake::new();
        usb.readings[0][2] = 1;
        usb.readings[1][2] = 1;
        let receipt = move_strip(&mut usb, FilmDirection::Previous).unwrap();
        assert_eq!(receipt.direction, FilmDirection::Previous);
        assert!(receipt.expected_index_reported());
        assert_eq!(usb.motion_count(), 1);
        assert_eq!(usb.commands[4], [0xd1, 0, 0, 0, 4, 0, 5, 1, 0, 1]);
    }
    #[test]
    fn physical_next_reports_a_loaded_zero_to_one_index_change() {
        let mut usb = Fake::new();
        usb.readings[1][3] = 1;
        usb.readings[2] = [0, 0, 1, 0, 30, 0, 0x0d, 0];
        let receipt = move_strip(&mut usb, FilmDirection::Next).unwrap();
        assert!(receipt.expected_index_reported());
        assert_eq!(receipt.status_before[2], 0);
        assert_eq!(receipt.status_after[2], 1);
        assert_eq!(usb.motion_count(), 1);
    }
    #[test]
    fn no_movement_at_index_edges_before_or_after_initialization() {
        for (direction, index) in [(FilmDirection::Next, 255), (FilmDirection::Previous, 0)] {
            for stage in [0, 1] {
                let mut usb = Fake::new();
                usb.readings[0][2] = 10;
                usb.readings[1][2] = 10;
                usb.readings[stage][2] = index;
                assert!(matches!(
                    move_strip(&mut usb, direction),
                    Err(FilmTransportError::MovementNotRequested(_))
                ));
                assert_eq!(usb.motion_count(), 0);
            }
        }
    }
    #[test]
    fn after_status_is_reported_without_inferring_distance() {
        let mut usb = Fake::new();
        let after = [0, 0, 0xff, 0x12, 0x34, 0, 0, 0];
        usb.readings[2] = after;
        assert_eq!(
            move_strip(&mut usb, FilmDirection::Next)
                .unwrap()
                .status_after,
            after
        );
        assert_eq!(usb.motion_count(), 1);
    }
    #[test]
    fn disconnect_after_submission_never_reissues_the_move() {
        let mut usb = Fake::new();
        usb.disconnect_after_motion = true;
        assert!(matches!(
            move_strip(&mut usb, FilmDirection::Next),
            Err(FilmTransportError::MovementUnconfirmed {
                status_before: INSERTED_STRIP,
                ..
            })
        ));
        assert_eq!(usb.motion_count(), 1);
    }
    #[test]
    fn loaded_profile_allows_relative_indices_and_focus_within_the_reported_limit() {
        for (index, focus) in [(0, 0), (0, 1), (255, 30)] {
            assert!(require_loaded_status(&[0, 0, index, focus, 30, 0, 0x0d, 1]).is_ok());
        }
        for flags in [0x05, 0x0d, 0x15, 0x1d, 0x35] {
            assert!(require_loaded_status(&[0, 0, 3, 0, 30, 0, flags, 0]).is_ok());
        }
        for (focus, max_focus, flags) in [
            (31, 30, 0x0d),
            (0, 31, 0x0d),
            (0, 30, 0x0c),
            (1, 30, 0x09),
            (0, 30, 0x8d),
        ] {
            assert!(require_loaded_status(&[0, 0, 0, focus, max_focus, 0, flags, 1]).is_err());
        }
    }
    #[test]
    fn unexpected_loader_state_or_failed_read_stops_before_movement() {
        for stage in [0, 1] {
            let mut usb = Fake::new();
            usb.readings[stage] = LEFT_EXIT;
            assert!(matches!(
                move_strip(&mut usb, FilmDirection::Next),
                Err(FilmTransportError::MovementNotRequested(_))
            ));
            assert_eq!(usb.motion_count(), 0);
        }
        let mut usb = Fake::new();
        usb.statuses[0] = 0x09;
        assert!(matches!(
            move_strip(&mut usb, FilmDirection::Next),
            Err(FilmTransportError::MovementNotRequested(_))
        ));
        assert_eq!(usb.motion_count(), 0);
    }
}
