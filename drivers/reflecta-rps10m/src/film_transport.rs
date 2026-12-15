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
    /// Wait for readiness and read one DD status without initializing or moving film.
    pub fn film_status(self) -> io::Result<[u8; 8]> {
        query_status(&mut self.into_scan_transport()?)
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

    /// Advance once only if both DD checks in this claim report the
    /// requested settled strip index, before and after focus preparation.
    pub fn advance_from(self, expected_index: u8) -> Result<TransportReceipt, FilmTransportError> {
        let mut session = self
            .into_scan_transport()
            .map_err(FilmTransportError::MovementNotRequested)?;
        move_strip_from(&mut session, FilmDirection::Next, Some(expected_index))
    }
}

// Only a standalone status request needs this readiness check. Capture, focus
// and film transport have their own measured command sequences.
fn query_status(usb: &mut impl Transport) -> io::Result<[u8; 8]> {
    wait_until_ready(usb)?;
    read_film_status(usb)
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

pub(crate) fn require_loaded_status(status: &[u8; 8]) -> io::Result<()> {
    if crate::worker::requires_restart(status) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unverified reflecta film state (0x4d). Once idle, clear the left exit before restarting. The scanner can eject the strip. Reload, reconnect and check alignment.",
        ));
    }
    if crate::worker::is_loaded_strip(status) {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        format!(
            "Film status {status:02x?} differs from the measured loaded strip profile. Check the film gate."
        ),
    ))
}

pub(crate) fn check_automatic_step(status: &[u8; 8], expected_index: Option<u8>) -> io::Result<()> {
    if expected_index.is_some() && crate::worker::possible_strip_end(status) {
        return Err(io::Error::other(
            "Possible end of the strip. Check the last frame before moving.",
        ));
    }
    Ok(())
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
    move_strip_from(usb, direction, None)
}

fn move_strip_from(
    usb: &mut impl Transport,
    direction: FilmDirection,
    expected_index: Option<u8>,
) -> Result<TransportReceipt, FilmTransportError> {
    use FilmTransportError::MovementNotRequested;
    let initial = read_film_status(usb).map_err(MovementNotRequested)?;
    check_start(&initial, direction).map_err(MovementNotRequested)?;
    check_automatic_step(&initial, expected_index).map_err(MovementNotRequested)?;
    if let Some(expected) = expected_index
        && initial[2] != expected
    {
        return Err(MovementNotRequested(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Expected strip index {expected}, received {}. Inspect the film position.",
                initial[2]
            ),
        )));
    }
    // The measured preparation command sets absolute focus. Preserve a valid
    // existing setting, or use the reference default after a newly loaded strip reports zero.
    let focus = initial[3].max(1);
    write_command_data(usb, 0xd1, &[0x10, focus, 0, 0]).map_err(MovementNotRequested)?;
    wait_until_ready(usb).map_err(MovementNotRequested)?;
    let before = read_film_status(usb).map_err(MovementNotRequested)?;
    check_start(&before, direction).map_err(MovementNotRequested)?;
    check_automatic_step(&before, expected_index).map_err(MovementNotRequested)?;
    if before[2] != initial[2] {
        return Err(MovementNotRequested(io::Error::new(
            io::ErrorKind::InvalidData,
            "The strip index changed during preparation. Check the film position before moving it.",
        )));
    }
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
    fn standalone_status_polls_only_readiness_then_reads_dd_once() {
        let mut usb = Fake::new();
        usb.statuses = [0x08, 0x00, 0x01, 0x00].into();
        usb.readings = [crate::worker::MOUNTED_AFTER_SCAN_STATUS].into();
        assert_eq!(
            query_status(&mut usb).unwrap(),
            crate::worker::MOUNTED_AFTER_SCAN_STATUS
        );
        assert!(usb.statuses.is_empty());
        assert!(usb.readings.is_empty());
        assert_eq!(usb.commands, [[0; 6], [0; 6], [0xdd, 0, 0, 0, 8, 0]]);
    }

    #[test]
    fn standalone_status_stops_on_readiness_error_and_never_resubmits_dd() {
        let mut usb = Fake::new();
        usb.statuses = [0x02].into();
        assert!(query_status(&mut usb).is_err());
        assert_eq!(usb.commands, [[0; 6]]);

        let mut usb = Fake::new();
        usb.statuses = [0x00, 0x08].into();
        assert!(query_status(&mut usb).is_err());
        assert_eq!(usb.commands, [[0; 6], [0xdd, 0, 0, 0, 8, 0]]);
        assert_eq!(usb.readings.len(), 3);
    }

    #[test]
    fn internal_status_sends_only_dd() {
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
    fn possible_end_blocks_an_automatic_step_before_and_after_preparation() {
        for stage in [0, 1] {
            let mut usb = Fake::new();
            usb.readings[stage] = [0, 0, 0, 1, 30, 0, 0x35, 0];
            assert!(matches!(
                move_strip_from(&mut usb, FilmDirection::Next, Some(0)),
                Err(FilmTransportError::MovementNotRequested(_))
            ));
            assert_eq!(usb.motion_count(), 0);
        }
    }

    #[test]
    fn guarded_advance_refuses_a_stale_index_before_preparation_or_motion() {
        for raw in [
            INSERTED_STRIP,
            crate::worker::E3_17_MOUNTED_STATUS,
            crate::worker::E3_17_MOUNTED_AFTER_SCAN_STATUS,
            crate::worker::E3_17_EMPTY_STATUS,
            crate::worker::STARTUP_STATUS,
            [0, 0, 1, 1, 30, 0, 0x4d, 1],
        ] {
            let mut usb = Fake::new();
            usb.readings[0] = raw;
            assert!(matches!(
                move_strip_from(&mut usb, FilmDirection::Next, Some(1)),
                Err(FilmTransportError::MovementNotRequested(_))
            ));
            assert_eq!(usb.commands, [[0xdd, 0, 0, 0, 8, 0]]);
        }
        let mut usb = Fake::new();
        usb.readings[1][2] = 1;
        assert!(matches!(
            move_strip_from(&mut usb, FilmDirection::Next, Some(0)),
            Err(FilmTransportError::MovementNotRequested(_))
        ));
        assert_eq!(usb.motion_count(), 0);
    }

    #[test]
    fn inserted_strip_07_does_not_authorize_an_unknown_preparation_readback() {
        for (focus, tail) in [(1, 0), (1, 1), (1, 7), (2, 7)] {
            let mut usb = Fake::new();
            usb.readings[0] = [0, 0, 0, 0, 30, 0, 0x0d, 7];
            usb.readings[1] = [0, 0, 0, focus, 30, 0, 0x0d, tail];
            usb.readings[2] = [0, 0, 1, 0, 30, 0, 0x0d, 0];
            let result = move_strip_from(&mut usb, FilmDirection::Next, Some(0));
            if focus == 2 {
                assert!(matches!(
                    result,
                    Err(FilmTransportError::MovementNotRequested(_))
                ));
                assert_eq!(usb.motion_count(), 0);
            } else {
                assert!(result.unwrap().expected_index_reported());
                assert_eq!(usb.motion_count(), 1);
            }
        }
    }

    #[test]
    fn guarded_advance_uses_the_measured_sequence_once_even_if_unconfirmed() {
        for (next, disconnected) in [(1, false), (0, false), (1, true)] {
            let mut usb = Fake::new();
            usb.readings[1][3] = 1;
            usb.readings[2] = [0, 0, next, 0, 30, 0, 0x0d, 0];
            usb.disconnect_after_motion = disconnected;
            let response = move_strip_from(&mut usb, FilmDirection::Next, Some(0));
            assert_eq!(usb.motion_count(), 1);
            assert_eq!(usb.commands[4], [0xd1, 0, 0, 0, 4, 0, 4, 1, 0, 0]);
            if disconnected {
                assert!(matches!(
                    response,
                    Err(FilmTransportError::MovementUnconfirmed { .. })
                ));
            } else {
                let receipt = response.unwrap();
                assert_eq!(receipt.status_before[2], 0);
                assert_eq!(receipt.status_after[2], next);
                assert_eq!(receipt.expected_index_reported(), next == 1);
                assert_eq!(
                    usb.commands.iter().map(|cmd| cmd[0]).collect::<Vec<_>>(),
                    [0xdd, 0xd1, 0, 0xdd, 0xd1, 0, 0xdd]
                );
            }
        }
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
    fn a_changed_index_during_preparation_prevents_an_extra_step() {
        for direction in [FilmDirection::Next, FilmDirection::Previous] {
            let mut usb = Fake::new();
            usb.readings[0][2] = 2;
            usb.readings[1][2] = 3;
            assert!(matches!(
                move_strip(&mut usb, direction),
                Err(FilmTransportError::MovementNotRequested(_))
            ));
            assert_eq!(usb.motion_count(), 0);
        }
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
    fn slide_slot_status_rejects_both_directions_before_any_focus_or_motion() {
        for status in [
            crate::worker::MOUNTED_STATUS,
            crate::worker::MOUNTED_AFTER_SCAN_STATUS,
            crate::worker::EMPTY_STATUS,
            crate::worker::EMPTY_AFTER_SCAN_STATUS,
        ] {
            for direction in [FilmDirection::Next, FilmDirection::Previous] {
                let mut usb = Fake::new();
                usb.readings[0] = status;
                assert!(matches!(
                    move_strip(&mut usb, direction),
                    Err(FilmTransportError::MovementNotRequested(_))
                ));
                assert_eq!(usb.commands, [[0xdd, 0, 0, 0, 8, 0]]);
            }
        }
    }

    #[test]
    fn unexpected_loader_state_or_failed_read_stops_before_movement() {
        for stage in [0, 1] {
            let mut usb = Fake::new();
            usb.readings[stage] = crate::worker::LEFT_EXIT_STATUS;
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
