//! Bounded current-frame acquisition on the observed RPS 10M bridge.

use crate::{
    calibration::{
        CALIBRATION_ROW_BYTES, CALIBRATION_ROWS, SENSOR_COLUMNS, ShadingCalibration, decode_shading,
    },
    focus::{self, FocusStatus, FocusVerification},
    identity_transaction::{poll_completion_status, prefix, wait_for_completion},
    transport::{IdentifiedScanner, Transport},
};
use scanner_interface::RawFrame;
use std::{io, thread, time::Duration};

const CONTROL_TIMEOUT: Duration = Duration::from_secs(1);
const COMPLETION_TIMEOUT: Duration = Duration::from_secs(2);
const BULK_CHUNK_BYTES: usize = 16 * 1024;
const MAX_READY_POLLS: usize = 16;
const READY_POLL_INTERVAL: Duration = Duration::from_secs(1);
const TEST_UNIT_READY: [u8; 6] = [0; 6];
const DPI: u32 = 1250;
const WIDTH: u16 = 1775;
const HEIGHT: u16 = 1196;
const COLOR_ROW_BYTES: u32 = 2 + 2 * WIDTH as u32;
const COLOR_ROWS: u32 = 3 * HEIGHT as u32;
const FRAME_WIRE_BYTES: u32 = COLOR_ROW_BYTES * COLOR_ROWS;
const CONFIG_QUERY_RESPONSE: [u8; 32] = [
    0x95, 0x00, 0x1c, 0x00, 0x04, 0x06, 0x04, 0x00, 0x00, 0x10, 0x10, 0x23, 0x11, 0x1c, 0x08, 0x10,
    0x10, 0x23, 0x11, 0x1c, 0x10, 0x10, 0x10, 0x23, 0x11, 0x1c, 0x20, 0x10, 0x10, 0x23, 0x11, 0x1c,
];
const EXPOSURE: [u8; 29] = [
    0x79, 0x0b, 0x79, 0x0b, 0x79, 0x0b, // R, G, B exposure times, 2937 each
    0, 0, 0, 0, 0, 0, // R, G, B offsets, then observed zero bytes
    19, 19, 19, 4, // R, G, B gains and lamp
    0, 0, 0x79, 0x0b, 0, 0, 19, 0, 0, 0, 0, 0, 0,
];

/// One complete acquisition with the scanner's literal RGB16 sample values.
pub struct CurrentFrame {
    pub frame: RawFrame,
    pub dpi: u32,
    pub shading: Option<ShadingCalibration>,
    pub focus: Option<FocusVerification>,
}

/// Runs the measured current-gate profile on an idle unit with test film loaded.
///
/// The scanner performs fresh calibration and one optical scan. The profile uses
/// fixed exposure and does not request film advance or ejection. The caller must
/// establish the starting film and scanner state before invoking this operation.
/// A claim is consumed even on error. Recovery after an incomplete scan is
/// specific to the physical unit.
pub fn capture_current_frame(scanner: IdentifiedScanner) -> io::Result<CurrentFrame> {
    capture_current_frame_with_focus(scanner, None)
}

/// Acquire once at the requested absolute focus. A complete image remains available
/// when the optional post-scan focus read fails. None uses the measured default of 1.
pub fn capture_current_frame_with_focus(
    scanner: IdentifiedScanner,
    position: Option<u8>,
) -> io::Result<CurrentFrame> {
    let mut usb = scanner.into_scan_transport()?;
    let result = acquire_image_bytes(&mut usb, position);
    let release = usb.release();
    let mut data = result?;
    if let Some(verification) = &mut data.focus {
        verification.release_warning = release.err().map(|error| error.to_string());
    } else {
        release?;
    }
    Ok(CurrentFrame {
        frame: decode_color_rows(&data.image, WIDTH, HEIGHT)?,
        dpi: DPI,
        shading: data.shading,
        focus: data.focus,
    })
}

#[derive(Debug)]
struct FrameBytes {
    image: Vec<u8>,
    shading: Option<ShadingCalibration>,
    focus: Option<FocusVerification>,
}

fn acquire_image_bytes(usb: &mut impl Transport, position: Option<u8>) -> io::Result<FrameBytes> {
    wait_for_scan_phase(usb, "initial readiness")?;
    write_command_data(usb, 0x0a, &[0x95, 0, 0, 0, 0, 0])?;
    let config_response = read_command_data(usb, read_rows(32), 32)?;
    require_profile_reply("configuration", &config_response, &CONFIG_QUERY_RESPONSE)?;
    wait_for_scan_phase(usb, "before profile setup")?;

    for selector in [0x14, 0x13] {
        for channel in [2, 4, 8] {
            write_command_data(usb, 0x0a, &[selector, 0, 4, 0, channel, 0, 100, 0])?;
        }
    }

    // The window runs from (0, 0) to (14200, 9566) on the 10000 ppi grid.
    write_command_data(
        usb,
        0x0a,
        &[
            0x12, 0, 0x0a, 0, 0x80, 0, 0, 0, 0, 0, 0x78, 0x37, 0x5e, 0x25,
        ],
    )?;
    write_command_data(usb, 0xdc, &EXPOSURE)?;
    write_command_data(
        usb,
        0x15,
        &[
            0, 0x0f, 0xe2, 0x04, 0x80, 0x20, 0x04, 0, 1, 0, 0, 0, 0, 0x80, 0x10, 0,
        ],
    )?;
    wait_for_scan_phase(usb, "before the film status check")?;
    let scan_config = crate::film_transport::read_film_status(usb)?;
    let before_scan = if let Some(position) = position {
        let current = FocusStatus::from_loaded(&scan_config)?;
        Some(focus::set_and_verify(usb, current, position)?)
    } else {
        crate::film_transport::require_scan_status(&scan_config)?;
        write_command_data(usb, 0xd1, &[0x10, 1, 0, 0])?;
        wait_for_scan_phase(usb, "before optical acquisition")?;
        None
    };
    expect_status(0x1b, command_status(usb, [0x1b, 0, 0, 0, 1, 0])?, 0x00)?;
    wait_for_scan_phase(usb, "before calibration data")?;

    let shading = {
        let rows = read_command_data(
            usb,
            read_rows(CALIBRATION_ROWS),
            CALIBRATION_ROW_BYTES as u32 * u32::from(CALIBRATION_ROWS),
        )?;
        wait_for_scan_phase(usb, "before reading the calibration mask")?;
        let mask = read_command_data(usb, [0x18, 0, 0, 0x1c, 0x11, 0], SENSOR_COLUMNS as u32)?;
        decode_shading(&rows, &mask, WIDTH)
    };
    let geometry = read_command_data(usb, [0x0f, 0, 0, 0, 18, 0], 18)?;
    // Require 1775 columns, 1196 rows, and 3550 payload bytes per color row.
    require_profile_reply(
        "image geometry",
        &geometry[..6],
        &[0xef, 0x06, 0xac, 0x04, 0xde, 0x0d],
    )?;
    wait_for_scan_phase(usb, "before image data")?;

    let mut image = Vec::with_capacity(FRAME_WIRE_BYTES as usize);
    let mut remaining = COLOR_ROWS;
    while remaining > 0 {
        let rows = remaining.min(u32::from(u8::MAX)) as u8;
        image.extend(read_command_data(
            usb,
            read_rows(rows),
            COLOR_ROW_BYTES * u32::from(rows),
        )?);
        remaining -= u32::from(rows);
    }
    let focus = before_scan.map(|before_scan| FocusVerification {
        requested: before_scan.current, // set_and_verify required equality with the request.
        before_scan,
        after_scan: wait_for_scan_phase(usb, "before the post-scan focus read")
            .and_then(|()| focus::read_status(usb))
            .map_err(|error| error.to_string()),
        release_warning: None,
    });
    Ok(FrameBytes {
        image,
        shading,
        focus,
    })
}

fn read_rows(rows: u8) -> [u8; 6] {
    [0x08, 0, 0, 0, rows, 0]
}

fn require_profile_reply(stage: &str, response: &[u8], expected: &[u8]) -> io::Result<()> {
    if response == expected {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        format!(
            "The scanner's {stage} reply differs from the measured acquisition profile: {response:02x?}"
        ),
    ))
}

pub(crate) fn write_command_data(
    usb: &mut impl Transport,
    opcode: u8,
    data: &[u8],
) -> io::Result<()> {
    let length = u8::try_from(data.len()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Command parameters exceed the one-byte length",
        )
    })?;
    let cdb = [opcode, 0, 0, 0, length, 0];
    send_command(usb, cdb)?;
    expect_status(opcode, usb.read_status(CONTROL_TIMEOUT)?, 0x00)?;
    write_register_bytes(usb, data)?;
    wait_for_completion(usb, COMPLETION_TIMEOUT)?;
    Ok(())
}

pub(crate) fn read_command_data(
    usb: &mut impl Transport,
    cdb: [u8; 6],
    bytes: u32,
) -> io::Result<Vec<u8>> {
    send_command(usb, cdb)?;
    // The command has already been submitted. While 03 is reported, only read
    // the bridge status; 01 opens the data phase for this same command.
    let (status, _, _) = poll_completion_status(usb, COMPLETION_TIMEOUT)?;
    expect_status(cdb[0], status, 0x01)?;
    let mut gate = [0; 8];
    gate[4..].copy_from_slice(&bytes.to_le_bytes());
    usb.write_register(0x04, 0x82, &gate)?;

    let mut data = Vec::with_capacity(bytes as usize);
    while data.len() < bytes as usize {
        let length = (bytes as usize - data.len()).min(BULK_CHUNK_BYTES);
        let chunk = usb.read_bulk(length)?;
        if chunk.len() != length {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "Command 0x{:02x} bulk transfer returned {} bytes, expected {length}",
                    cdb[0],
                    chunk.len()
                ),
            ));
        }
        data.extend_from_slice(&chunk);
    }

    wait_for_completion(usb, COMPLETION_TIMEOUT)?;
    Ok(data)
}

fn send_command(usb: &mut impl Transport, cdb: [u8; 6]) -> io::Result<()> {
    prefix(usb, 0xe0)?;
    write_register_bytes(usb, &cdb)
}

fn write_register_bytes(usb: &mut impl Transport, bytes: &[u8]) -> io::Result<()> {
    for &byte in bytes {
        usb.write_register(0x0c, 0x85, &[byte])?;
    }
    Ok(())
}

fn command_status(usb: &mut impl Transport, cdb: [u8; 6]) -> io::Result<u8> {
    send_command(usb, cdb)?;
    let (status, _, _) = poll_completion_status(usb, COMPLETION_TIMEOUT)?;
    Ok(status)
}

fn expect_status(opcode: u8, status: u8, expected: u8) -> io::Result<()> {
    if status == expected {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "Command 0x{opcode:02x} returned status 0x{status:02x}, expected 0x{expected:02x}"
    )))
}

fn wait_for_scan_phase(usb: &mut impl Transport, phase: &str) -> io::Result<()> {
    wait_until_ready(usb)
        .map_err(|error| io::Error::new(error.kind(), format!("Scanner {phase}: {error}")))
}

pub(crate) fn wait_until_ready(usb: &mut impl Transport) -> io::Result<()> {
    for poll in 1..=MAX_READY_POLLS {
        match command_status(usb, TEST_UNIT_READY)? {
            0x00 => return Ok(()),
            0x08 if poll < MAX_READY_POLLS => thread::sleep(READY_POLL_INTERVAL),
            0x08 => break,
            status => return expect_status(TEST_UNIT_READY[0], status, 0x00),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "Scanner remained busy after bounded readiness polling",
    ))
}

fn decode_color_rows(wire: &[u8], width: u16, height: u16) -> io::Result<RawFrame> {
    let columns = usize::from(width);
    let rows = usize::from(height);
    let row_bytes = 2 + columns * 2;
    let wire_bytes = row_bytes
        .checked_mul(rows)
        .and_then(|bytes| bytes.checked_mul(3));
    if wire_bytes != Some(wire.len()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Image byte count does not match the reported color row geometry",
        ));
    }

    let mut samples = vec![0; columns * rows * 3];
    let mut next_row = [0; 3];
    for row in wire.chunks_exact(row_bytes) {
        let channel = match &row[..2] {
            b"RR" => 0,
            b"GG" => 1,
            b"BB" => 2,
            tag => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("Unexpected color row tag {tag:02x?}"),
                ));
            }
        };
        let y = next_row[channel];
        if y >= rows {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("More than {rows} rows with color tag {:02x?}", &row[..2]),
            ));
        }
        let first = y * columns * 3 + channel;
        for (x, &word) in row[2..].as_chunks::<2>().0.iter().enumerate() {
            samples[first + x * 3] = u16::from_le_bytes(word);
        }
        next_row[channel] += 1;
    }

    // The total byte count and individual channel limits establish equal counts.
    RawFrame::new(u32::from(width), u32::from(height), samples)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[derive(Default)]
    struct Fixture {
        statuses: VecDeque<u8>,
        chunks: VecDeque<(usize, Option<Vec<u8>>)>,
        commands: Vec<Vec<u8>>,
        gates: Vec<[u8; 8]>,
    }

    impl Fixture {
        fn receive(&mut self, length: usize, response: Option<&[u8]>) {
            self.statuses.extend([0x01, 0x03, 0x00]);
            match response {
                Some(response) => self.chunks.push_back((length, Some(response.to_vec()))),
                None => {
                    self.chunks
                        .extend(std::iter::repeat_n((16_384, None), length / 16_384));
                    let tail = length % 16_384;
                    if tail != 0 {
                        self.chunks.push_back((tail, None));
                    }
                }
            }
        }
    }

    impl Transport for Fixture {
        fn write_register(&mut self, request: u8, register: u16, data: &[u8]) -> io::Result<()> {
            match (request, register, data) {
                (0x0c, 0x88, [0xe0]) => self.commands.push(Vec::new()),
                (0x0c, 0x85, [byte]) => self.commands.last_mut().unwrap().push(*byte),
                (0x04, 0x82, gate) => self.gates.push(gate.try_into().unwrap()),
                (0x0c, 0x88 | 0x87, [_]) => {}
                other => panic!("Unexpected write {other:02x?}"),
            }
            Ok(())
        }

        fn read_status(&mut self, _timeout: Duration) -> io::Result<u8> {
            Ok(self.statuses.pop_front().expect("unexpected status read"))
        }

        fn read_bulk(&mut self, length: usize) -> io::Result<Vec<u8>> {
            let (expected, response) = self.chunks.pop_front().expect("unexpected bulk read");
            assert_eq!(length, expected);
            Ok(response.unwrap_or_else(|| vec![0; length]))
        }
    }

    #[test]
    fn refuses_motion_when_the_configuration_does_not_match() {
        let mut usb = Fixture::default();
        usb.statuses
            .extend([0x03, 0x08, 0x03, 0x00, 0x00, 0x03, 0x00]);
        usb.receive(32, Some(&[0; 32]));

        let error = acquire_image_bytes(&mut usb, None).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        assert_eq!(
            usb.commands,
            [
                vec![0, 0, 0, 0, 0, 0],
                vec![0, 0, 0, 0, 0, 0],
                vec![0x0a, 0, 0, 0, 6, 0, 0x95, 0, 0, 0, 0, 0],
                vec![0x08, 0, 0, 0, 32, 0],
            ]
        );
        assert!(usb.statuses.is_empty());
        assert!(usb.chunks.is_empty());
    }

    fn capture_fixture(initial_film_status: [u8; 8], focus_readback: Option<[u8; 8]>) -> Fixture {
        let mut usb = Fixture::default();
        usb.statuses.extend([0x00, 0x00, 0x00]);
        usb.receive(32, Some(&CONFIG_QUERY_RESPONSE));
        usb.statuses.push_back(0x00);
        for _ in 0..9 {
            usb.statuses.extend([0x00, 0x00]);
        }
        usb.statuses.push_back(0x00);
        usb.receive(8, Some(&initial_film_status));
        usb.statuses.extend([0, 0, 0]);
        if let Some(readback) = focus_readback {
            usb.receive(8, Some(&readback));
        }
        usb.statuses.extend([0x00, 0x08, 0x00]);
        usb.receive(2_012_080, None);
        usb.statuses.push_back(0x00);
        usb.receive(7_185, None);
        usb.receive(
            18,
            Some(&[
                0xef, 0x06, 0xac, 0x04, 0xde, 0x0d, 8, 8, 0xb3, 0x2a, 0, 0, 0, 0, 0, 0, 0, 0,
            ]),
        );
        usb.statuses.push_back(0x00);
        for _ in 0..14 {
            usb.receive(905_760, None);
        }
        usb.receive(63_936, None);
        usb
    }

    #[test]
    fn capture_at_selected_focus_sets_once_and_preserves_a_complete_frame_on_postcheck_failure() {
        let initial = [0, 0, 2, 1, 30, 0, 0x1d, 0];
        let focused = [0, 0, 2, 15, 30, 0, 0x1d, 0];
        for postcheck_succeeds in [true, false] {
            let mut usb = capture_fixture(initial, Some(focused));
            // A finishing acquisition can be mechanically busy (08). Once ready,
            // its DD data phase can still be pending (03) before becoming readable (01).
            usb.statuses.extend([0x08, 0x00, 0x03, 0x03]);
            if postcheck_succeeds {
                usb.receive(8, Some(&focused));
            } else {
                usb.statuses.push_back(0x09);
            }
            let frame = acquire_image_bytes(&mut usb, Some(15)).unwrap();
            assert_eq!(frame.image.len(), FRAME_WIRE_BYTES as usize);
            let focus = frame.focus.unwrap();
            assert_eq!(focus.before_scan.current, 15);
            assert_eq!(focus.before_scan.relative_index, 2);
            assert_eq!(focus.matched_before_and_after(), postcheck_succeeds);
            assert_eq!(focus.after_scan.is_ok(), postcheck_succeeds);
            let last_image = usb.commands.iter().rposition(|cmd| cmd[0] == 0x08).unwrap();
            assert_eq!(
                usb.commands[last_image + 1..],
                [TEST_UNIT_READY, TEST_UNIT_READY, [0xdd, 0, 0, 0, 8, 0]]
            );
            assert!(usb.statuses.is_empty());
            let setters: Vec<_> = usb.commands.iter().filter(|cmd| cmd[0] == 0xd1).collect();
            assert_eq!(setters, [&[0xd1, 0, 0, 0, 4, 0, 0x10, 15, 0, 0]]);
        }
    }

    #[test]
    fn stalled_data_phase_times_out_without_gating_bulk_or_resending_the_cdb() {
        let cdb = [0xdd, 0, 0, 0, 8, 0];
        let mut usb = Fixture::default();
        usb.statuses.extend([3; 64]);
        let error = read_command_data(&mut usb, cdb, 8).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(usb.commands, [cdb]);
        assert!(usb.gates.is_empty());
    }

    #[test]
    fn manual_focus_needs_a_loaded_strip_valid_range_and_correct_same_frame_readback() {
        let initial = [0, 0, 2, 1, 30, 0, 0x1d, 0];
        for (status, position) in [
            (initial, 0),
            (initial, 31),
            ([0, 0, 225, 3, 0, 0, 8, 0], 15),
        ] {
            let mut usb = capture_fixture(status, None);
            assert!(acquire_image_bytes(&mut usb, Some(position)).is_err());
            assert!(
                !usb.commands
                    .iter()
                    .any(|cmd| cmd[0] == 0xd1 || cmd[0] == 0x1b)
            );
        }
        for (index, position) in [(2, 14), (3, 15)] {
            let readback = [0, 0, index, position, 30, 0, 0x1d, 0];
            let mut usb = capture_fixture(initial, Some(readback));
            assert!(acquire_image_bytes(&mut usb, Some(15)).is_err());
            assert_eq!(usb.commands.iter().filter(|cmd| cmd[0] == 0xd1).count(), 1);
            assert!(!usb.commands.iter().any(|cmd| cmd[0] == 0x1b));
        }
    }

    #[test]
    fn captures_the_measured_blocks_and_completes_the_final_read() {
        let mut usb = capture_fixture([0, 0, 0xe1, 0x03, 0, 0, 8, 0], None);
        let frame = acquire_image_bytes(&mut usb, None).unwrap();
        assert_eq!(frame.image.len(), 12_744_576);
        assert!(frame.shading.is_none());
        assert!(frame.focus.is_none());
        let commands: Vec<[u8; 6]> = usb
            .commands
            .iter()
            .map(|cmd| *cmd.first_chunk::<6>().unwrap())
            .collect();
        assert_eq!(
            &commands[..21],
            &[
                [0, 0, 0, 0, 0, 0],
                [0x0a, 0, 0, 0, 6, 0],
                [0x08, 0, 0, 0, 32, 0],
                [0, 0, 0, 0, 0, 0],
                [0x0a, 0, 0, 0, 8, 0],
                [0x0a, 0, 0, 0, 8, 0],
                [0x0a, 0, 0, 0, 8, 0],
                [0x0a, 0, 0, 0, 8, 0],
                [0x0a, 0, 0, 0, 8, 0],
                [0x0a, 0, 0, 0, 8, 0],
                [0x0a, 0, 0, 0, 14, 0],
                [0xdc, 0, 0, 0, 29, 0],
                [0x15, 0, 0, 0, 16, 0],
                [0, 0, 0, 0, 0, 0],
                [0xdd, 0, 0, 0, 8, 0],
                [0xd1, 0, 0, 0, 4, 0],
                [0, 0, 0, 0, 0, 0],
                [0x1b, 0, 0, 0, 1, 0],
                [0, 0, 0, 0, 0, 0],
                [0, 0, 0, 0, 0, 0],
                [0x08, 0, 0, 0, 140, 0],
            ]
        );
        assert_eq!(
            &commands[21..25],
            &[
                [0, 0, 0, 0, 0, 0],
                [0x18, 0, 0, 0x1c, 0x11, 0],
                [0x0f, 0, 0, 0, 18, 0],
                [0, 0, 0, 0, 0, 0],
            ]
        );
        assert_eq!(&commands[25..39], &[[0x08, 0, 0, 0, 0xff, 0]; 14]);
        assert_eq!(&commands[39..], &[[0x08, 0, 0, 0, 0x12, 0]]);
        assert_eq!(&usb.gates[5..19], &[[0, 0, 0, 0, 0x20, 0xd2, 0x0d, 0]; 14]);
        assert_eq!(usb.gates[19], [0, 0, 0, 0, 0xc0, 0xf9, 0, 0]);
        assert!(usb.statuses.is_empty());
        assert!(usb.chunks.is_empty());
    }

    #[test]
    fn staggered_channel_rows_preserve_every_sample_and_orientation() {
        let wire = [
            *b"BB\x07\xf0\x00\x01",
            *b"BB\x0f\x10\xff\xff",
            *b"GG\x37\x33\x01\x80",
            *b"RR\xff\x17\x23\x14",
            *b"GG\x01\x00\x00\x00",
            *b"RR\xff\x7f\x83\x02",
        ]
        .concat();
        let frame = decode_color_rows(&wire, 2, 2).unwrap();
        assert_eq!((frame.width(), frame.height()), (2, 2));
        assert_eq!(
            frame.samples(),
            &[
                0x17ff, 0x3337, 0xf007, 0x1423, 0x8001, 0x0100, 0x7fff, 0x0001, 0x100f, 0x0283, 0,
                0xffff,
            ]
        );
    }

    #[test]
    fn rejects_bad_color_tags_counts_and_truncation() {
        let valid = *b"GG\x00\x01RR\x00\x01BB\x00\x01";
        assert!(decode_color_rows(&valid[..11], 1, 1).is_err());
        let mut bad = valid;
        bad[..2].copy_from_slice(b"RG");
        assert!(decode_color_rows(&bad, 1, 1).is_err());
        bad[..2].copy_from_slice(b"RR");
        assert!(decode_color_rows(&bad, 1, 1).is_err());
    }
}
