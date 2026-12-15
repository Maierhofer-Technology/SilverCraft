//! Bounded current-frame acquisition on the observed RPS 10M bridge.

use crate::{
    calibration::{
        CALIBRATION_ROW_BYTES, CALIBRATION_ROWS, SENSOR_COLUMNS, ShadingCalibration, decode_shading,
    },
    controls::{
        Channels, Settings, capabilities, geometry, high_resolution_strip_capabilities,
        infrared_capabilities,
    },
    focus::{self, FocusStatus, FocusVerification},
    identity_transaction::{poll_completion_status, prefix, wait_for_completion},
    transport::{IdentifiedScanner, Transport},
    worker::{
        INSERTED_STRIP_17, LEFT_EXIT_STATUS, STARTUP_STATUS, is_empty_gate, is_mounted_slide,
        validate_high_resolution_strip,
    },
};
use scanner_interface::RawFrame;
use std::{io, thread, time::Duration};

const CONTROL_TIMEOUT: Duration = Duration::from_secs(1);
const COMPLETION_TIMEOUT: Duration = Duration::from_secs(2);
const BULK_CHUNK_BYTES: usize = 16 * 1024;
const MAX_READY_POLLS: usize = 16;
// Only the separate 5,000 ppi strip pass waits after each completed image
// block. The overall high-resolution USB deadline still includes these pauses.
const STRIP_BLOCK_PAUSE: Duration = Duration::from_millis(150);
const READY_POLL_INTERVAL: Duration = Duration::from_secs(1);
const TEST_UNIT_READY: [u8; 6] = [0; 6];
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

pub use crate::protocol::acquisition::CurrentFrame;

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
    capture_configured(scanner, false, position, Settings::default())
}

/// Bench experiment for an operator-confirmed front-mounted slide. The two
/// status checks and optical acquisition share one claim. No D1 is issued.
pub(crate) fn capture_mounted(scanner: IdentifiedScanner) -> io::Result<CurrentFrame> {
    capture_configured(scanner, true, None, Settings::default())
}

#[derive(Clone, Copy)]
enum CaptureMode {
    HighResolutionStrip { expected_index: u8, focus: u8 },
    CurrentGate(Option<u8>),
    Mounted,
    InfraredStrip,
}

/// Run one verified profile on the current gate or on a front-mounted slide.
/// Explicit strip focus and mounted slide capture are mutually exclusive.
pub fn capture_configured(
    scanner: IdentifiedScanner,
    mounted_slide: bool,
    focus: Option<u8>,
    settings: Settings,
) -> io::Result<CurrentFrame> {
    settings.validate(mounted_slide, focus)?;
    let mode = if mounted_slide {
        CaptureMode::Mounted
    } else {
        CaptureMode::CurrentGate(focus)
    };
    capture_mode(scanner, mode, settings)
}

/// One 1,250 ppi RGB16 and IR16 exposure on a settled loaded strip.
/// The channel grids have equal dimensions. Optical registration is unverified.
pub fn capture_infrared_strip(scanner: IdentifiedScanner) -> io::Result<CurrentFrame> {
    capture_mode(scanner, CaptureMode::InfraredStrip, Settings::default())
}

/// One stationary high-resolution RGB16 exposure with fixed 100% settings.
pub(crate) fn capture_high_resolution_strip(
    scanner: IdentifiedScanner,
    expected_index: u8,
    focus: u8,
) -> io::Result<CurrentFrame> {
    capture_mode(
        scanner,
        CaptureMode::HighResolutionStrip {
            expected_index,
            focus,
        },
        high_resolution_strip_capabilities().settings,
    )
}

/// The post-D1 status may differ only at the requested focus byte. This
/// stricter check is local to this operation and cannot enable film transport.
fn high_resolution_gate(
    usb: &mut impl Transport,
    expected_index: u8,
    expected_focus: u8,
) -> io::Result<FocusStatus> {
    let raw = crate::film_transport::read_film_status(usb)?;
    let mut expected = INSERTED_STRIP_17;
    expected[3] = expected_focus;
    if raw != expected || raw[2] != expected_index {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The 5000 ppi strip position or focus differs from the measured state. Inspect the gate before another request.",
        ));
    }
    Ok(FocusStatus {
        current: raw[3],
        minimum: 1,
        maximum: raw[4],
        relative_index: raw[2],
    })
}

fn capture_mode(
    scanner: IdentifiedScanner,
    mode: CaptureMode,
    settings: Settings,
) -> io::Result<CurrentFrame> {
    let mut usb = scanner.into_scan_transport()?;
    let result = acquire_image_bytes(&mut usb, mode, settings);
    let release = usb.release();
    let mut data = result?;
    if let Some(verification) = &mut data.focus {
        verification.release_warning = release.err().map(|error| error.to_string());
    } else {
        release?;
    }
    Ok(CurrentFrame {
        frame: decode_rows(
            &data.image,
            data.width,
            data.height,
            matches!(mode, CaptureMode::InfraredStrip),
        )?,
        dpi: settings.resolution_ppi,
        shading: data.shading,
        focus: data.focus,
    })
}

#[derive(Debug)]
struct FrameBytes {
    width: u16,
    height: u16,
    image: Vec<u8>,
    shading: Option<ShadingCalibration>,
    focus: Option<FocusVerification>,
}

// A loaded strip went from STARTUP_STATUS to SETTLED after a power cycle.
// Byte 5 has no confirmed meaning. Never accept the first state or infer
// readiness if anything else changed, including the relative index.
const SETTLED: [u8; 8] = [0, 0, 0, 0, 30, 0, 0x0d, 1];
const RESTART_POLLS: usize = 30;
const RESTART_INTERVAL: Duration = Duration::from_secs(3);

fn scan_gate(usb: &mut impl Transport, interval: Duration) -> io::Result<[u8; 8]> {
    let first = crate::film_transport::read_film_status(usb)?;
    if first != STARTUP_STATUS {
        return Ok(first);
    }
    for _ in 0..RESTART_POLLS {
        thread::sleep(interval);
        match crate::film_transport::read_film_status(usb)? {
            SETTLED => return Ok(SETTLED),
            STARTUP_STATUS => continue,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "The film state changed after startup. Check the strip position before scanning.",
                ));
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::WouldBlock,
        "The film gate is not ready after startup. Wait for the scanner to settle and check the strip.",
    ))
}

fn require_mounted(usb: &mut impl Transport) -> io::Result<[u8; 8]> {
    match crate::film_transport::read_film_status(usb)? {
        raw if is_mounted_slide(&raw) => Ok(raw),
        raw if is_empty_gate(&raw) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "The reflecta slide slot is empty. Insert a mounted slide before scanning.",
        )),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The reflecta status differs from the measured mounted slide profile. Check the slide slot and strip path.",
        )),
    }
}

fn verify_configuration(usb: &mut impl Transport) -> io::Result<()> {
    write_command_data(usb, 0x0a, &[0x95, 0, 0, 0, 0, 0])?;
    let config_response = read_command_data(usb, read_rows(32), 32)?;
    require_profile_reply("configuration", &config_response, &CONFIG_QUERY_RESPONSE)?;
    wait_for_scan_phase(usb, "before profile setup")
}

fn configure_channels(usb: &mut impl Transport, settings: Settings) -> io::Result<()> {
    let selectors = match settings.channels {
        Channels::Rgb => [2, 4, 8],
    };
    // Only the three 0x13 values changed in the measured mounted slide trial.
    for (selector, value) in [(0x14, 100), (0x13, settings.relative_exposure_percent)] {
        for channel in selectors {
            write_command_data(usb, 0x0a, &[selector, 0, 4, 0, channel, 0, value, 0])?;
        }
    }

    Ok(())
}

fn set_frame_window(usb: &mut impl Transport) -> io::Result<()> {
    // The window runs from (0, 0) to (14200, 9566) on the 10000 ppi grid.
    write_command_data(
        usb,
        0x0a,
        &[
            0x12, 0, 0x0a, 0, 0x80, 0, 0, 0, 0, 0, 0x78, 0x37, 0x5e, 0x25,
        ],
    )
}

fn apply_fixed_exposure(usb: &mut impl Transport) -> io::Result<()> {
    write_command_data(usb, 0xdc, &EXPOSURE)
}

fn set_image_mode(
    usb: &mut impl Transport,
    settings: Settings,
    mode: CaptureMode,
) -> io::Result<()> {
    let [low, high] = u16::try_from(settings.resolution_ppi)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "Invalid profile resolution."))?
        .to_le_bytes();
    // Independent observation isolated byte 4 of the mode payload.
    // The setup still uses the three existing RGB channel keys.
    let channel_mode = match mode {
        CaptureMode::InfraredStrip => 0x90,
        CaptureMode::Mounted
        | CaptureMode::CurrentGate(_)
        | CaptureMode::HighResolutionStrip { .. } => 0x80,
    };
    write_command_data(
        usb,
        0x15,
        &[
            0,
            0x0f,
            low,
            high,
            channel_mode,
            0x20,
            0x04,
            0,
            1,
            0,
            0,
            0,
            0,
            0x80,
            0x10,
            0,
        ],
    )
}

fn setup_profile(
    usb: &mut impl Transport,
    settings: Settings,
    mode: CaptureMode,
) -> io::Result<()> {
    verify_configuration(usb)?;
    configure_channels(usb, settings)?;
    set_frame_window(usb)?;
    apply_fixed_exposure(usb)?;
    set_image_mode(usb, settings, mode)?;
    wait_for_scan_phase(usb, "before the film status check")
}

fn acquire_image_bytes(
    usb: &mut impl Transport,
    mode: CaptureMode,
    settings: Settings,
) -> io::Result<FrameBytes> {
    let (width, height) = geometry(settings.resolution_ppi)?;
    let infrared = matches!(mode, CaptureMode::InfraredStrip);
    if infrared && settings != Settings::default() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "The infrared strip profile has fixed capture settings.",
        ));
    }
    let high_resolution = settings.resolution_ppi != 1250;
    if let CaptureMode::HighResolutionStrip {
        expected_index,
        focus,
    } = mode
    {
        validate_high_resolution_strip(expected_index, focus)?;
        if settings != high_resolution_strip_capabilities().settings {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "The high-resolution strip profile has fixed RGB16 capture settings.",
            ));
        }
    } else if high_resolution
        && (!matches!(mode, CaptureMode::Mounted) || settings.relative_exposure_percent != 100)
    {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Higher resolution requires a mounted slide at 100% relative exposure.",
        ));
    }
    wait_for_scan_phase(usb, "initial readiness")?;
    let before_scan = match mode {
        CaptureMode::HighResolutionStrip {
            expected_index,
            focus,
        } => {
            high_resolution_gate(usb, expected_index, 0)?;
            setup_profile(usb, settings, mode)?;
            high_resolution_gate(usb, expected_index, 0)?;
            focus::request_absolute(usb, focus)?;
            Some(high_resolution_gate(usb, expected_index, focus)?)
        }
        CaptureMode::Mounted => {
            let first = require_mounted(usb)?;
            setup_profile(usb, settings, mode)?;
            if require_mounted(usb)? != first {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "The mounted slide status changed during setup. Check the slide slot before scanning.",
                ));
            }
            None
        }
        CaptureMode::InfraredStrip => {
            setup_profile(usb, settings, mode)?;
            // Reject startup, slide and left-exit states. Require readback of
            // the fixed focus on the same loaded index before any exposure.
            let current = focus::read_status(usb)?;
            Some(focus::set_and_verify(
                usb,
                current,
                infrared_capabilities().focus,
            )?)
        }
        CaptureMode::CurrentGate(position) => {
            setup_profile(usb, settings, mode)?;
            let scan_config = scan_gate(usb, RESTART_INTERVAL)?;
            if position.is_none() && scan_config == LEFT_EXIT_STATUS {
                // This separately measured gate has no loaded-strip focus readback.
                write_command_data(usb, 0xd1, &[0x10, capabilities().strip_focus_default, 0, 0])?;
                wait_for_scan_phase(usb, "before optical acquisition")?;
                None
            } else {
                let current = FocusStatus::from_loaded(&scan_config)?;
                let observed = focus::set_and_verify(
                    usb,
                    current,
                    position.unwrap_or(capabilities().strip_focus_default),
                )?;
                // Only a manual focus request asks for a post-scan measurement.
                position.map(|_| observed)
            }
        }
    };
    if high_resolution {
        usb.begin_high_resolution_scan();
    }
    let start = command_status(usb, [0x1b, 0, 0, 0, 1, 0])?;
    if start == 0x02 {
        if matches!(mode, CaptureMode::Mounted) {
            return Err(io::Error::other(
                "The reflecta rejected mounted slide scan start (0x1b, status 0x02). No retry. Wait for the scanner to stop and check the slide slot.",
            ));
        }
        return Err(io::Error::other(
            "The reflecta rejected scan start (0x1b, status 0x02). No retry. Once idle, clear the left exit before restarting. The scanner can eject the strip. Reload, reconnect and check alignment.",
        ));
    }
    expect_status(0x1b, start, 0x00)?;
    wait_for_scan_phase(usb, "before calibration data")?;

    let shading = {
        let rows = read_command_data(
            usb,
            read_rows(CALIBRATION_ROWS),
            CALIBRATION_ROW_BYTES as u32 * u32::from(CALIBRATION_ROWS),
        )?;
        wait_for_scan_phase(usb, "before reading the calibration mask")?;
        let mask = read_command_data(usb, [0x18, 0, 0, 0x1c, 0x11, 0], SENSOR_COLUMNS as u32)?;
        // The 5,000 ppi mask selected one continuous span. Keep its sensor
        // order without assuming an absolute offset or physical registration.
        if settings.resolution_ppi == 5000
            && mask
                .split(|&v| v != 0)
                .filter(|span| !span.is_empty())
                .count()
                != 1
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The 5,000 ppi calibration requires one contiguous sensor span.",
            ));
        }
        decode_shading(&rows, &mask, width as u16)
    };
    if high_resolution && shading.is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The reflecta high-resolution calibration did not match the measured profile.",
        ));
    }
    let reply = read_command_data(usb, [0x0f, 0, 0, 0, 18, 0], 18)?;
    let payload = width * 2;
    let expected = [width, height, payload].map(|n| (n as u16).to_le_bytes());
    require_profile_reply("image geometry", &reply[..6], expected.as_flattened())?;
    wait_for_scan_phase(usb, "before image data")?;

    let mut remaining = if infrared { 4 } else { 3 } * height;
    let row_bytes = 2 + payload;
    let mut image = Vec::with_capacity((row_bytes * remaining) as usize);
    let total_rows = remaining;
    let paced = matches!(mode, CaptureMode::HighResolutionStrip { .. });
    while remaining > 0 {
        let rows = remaining.min(u32::from(u8::MAX)) as u8;
        let block = read_command_data(usb, read_rows(rows), row_bytes * u32::from(rows))
            .map_err(|error| {
                if !paced {
                    return error;
                }
                let done = total_rows - remaining;
                io::Error::new(
                    error.kind(),
                    format!("Image read after {done} of {total_rows} channel rows failed. No retry. {error}"),
                )
            })?;
        image.extend(block);
        remaining -= u32::from(rows);
        if paced {
            thread::sleep(STRIP_BLOCK_PAUSE);
        }
    }
    let focus = before_scan.map(|before_scan| FocusVerification {
        requested: before_scan.current, // The pre-scan readback must equal the request.
        before_scan,
        after_scan: wait_for_scan_phase(usb, "before the post-scan focus read")
            .and_then(|()| match mode {
                CaptureMode::HighResolutionStrip { expected_index, .. } => {
                    high_resolution_gate(usb, expected_index, 0)
                }
                _ => focus::read_status(usb),
            })
            .map_err(|error| error.to_string()),
        release_warning: None,
    });
    Ok(FrameBytes {
        width: width as u16,
        height: height as u16,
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

#[cfg(test)]
fn decode_color_rows(wire: &[u8], width: u16, height: u16) -> io::Result<RawFrame> {
    decode_rows(wire, width, height, false)
}

fn decode_rows(wire: &[u8], width: u16, height: u16, infrared: bool) -> io::Result<RawFrame> {
    let columns = usize::from(width);
    let rows = usize::from(height);
    let row_bytes = 2 + columns * 2;
    let wire_bytes = row_bytes
        .checked_mul(rows)
        .and_then(|bytes| bytes.checked_mul(if infrared { 4 } else { 3 }));
    if wire_bytes != Some(wire.len()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Image byte count does not match the reported color row geometry",
        ));
    }

    let mut samples = vec![0; columns * rows * 3];
    let mut ir = Vec::with_capacity(if infrared { columns * rows } else { 0 });
    let mut next_row = [0; 4];
    for row in wire.chunks_exact(row_bytes) {
        let channel = match &row[..2] {
            b"RR" => 0,
            b"GG" => 1,
            b"BB" => 2,
            b"II" if infrared => 3,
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
        let words = row[2..].as_chunks::<2>().0;
        if channel == 3 {
            ir.extend(words.iter().copied().map(u16::from_le_bytes));
        } else {
            let first = y * columns * 3 + channel;
            for (x, &word) in words.iter().enumerate() {
                samples[first + x * 3] = u16::from_le_bytes(word);
            }
        }
        next_row[channel] += 1;
    }

    // The total byte count and individual channel limits establish equal counts.
    let frame = RawFrame::new(u32::from(width), u32::from(height), samples)?;
    if infrared {
        frame.with_infrared(ir)
    } else {
        Ok(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::{E3_EMPTY_STATUS, E3_MOUNTED_AFTER_SCAN_STATUS, E3_MOUNTED_STATUS};
    use crate::worker::{
        EMPTY_AFTER_SCAN_STATUS, EMPTY_STATUS, MOUNTED_AFTER_SCAN_STATUS, MOUNTED_STATUS,
    };
    use std::collections::VecDeque;

    const WIDTH: u16 = 1775;
    const HEIGHT: u16 = 1196;
    const FRAME_WIRE_BYTES: u32 = 12_744_576;

    #[derive(Default)]
    struct Fixture {
        high_resolution: bool,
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
        fn begin_high_resolution_scan(&mut self) {
            assert!(!self.high_resolution);
            self.high_resolution = true;
        }
        fn high_resolution_active(&self) -> bool {
            self.high_resolution
        }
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

        let error = acquire_image_bytes(
            &mut usb,
            CaptureMode::CurrentGate(None),
            Settings::default(),
        )
        .unwrap_err();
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

    #[test]
    fn restart_rechecks_only_status_and_requires_the_same_settled_gate() {
        let changed_index = [0, 0, 1, 0, 30, 0, 0x0d, 1];
        for (states, expected) in [
            (vec![SETTLED], Ok(SETTLED)),
            (vec![STARTUP_STATUS, STARTUP_STATUS, SETTLED], Ok(SETTLED)),
            (
                vec![STARTUP_STATUS, changed_index],
                Err(io::ErrorKind::InvalidData),
            ),
            (
                vec![STARTUP_STATUS; RESTART_POLLS + 1],
                Err(io::ErrorKind::WouldBlock),
            ),
        ] {
            let mut usb = Fixture::default();
            for state in &states {
                usb.receive(8, Some(state));
            }
            assert_eq!(
                scan_gate(&mut usb, Duration::ZERO).map_err(|e| e.kind()),
                expected
            );
            assert_eq!(usb.commands, vec![[0xdd, 0, 0, 0, 8, 0]; states.len()]);
            assert!(usb.statuses.is_empty());
            assert!(usb.chunks.is_empty());
        }
    }

    fn capture_fixture(initial_film_status: [u8; 8], focus_readback: Option<[u8; 8]>) -> Fixture {
        scan_fixture(initial_film_status, focus_readback, 0x00)
    }

    fn scan_fixture(
        initial_film_status: [u8; 8],
        focus_readback: Option<[u8; 8]>,
        start: u8,
    ) -> Fixture {
        profile_fixture(None, initial_film_status, focus_readback, start)
    }

    fn profile_fixture(
        mounted_precheck: Option<[u8; 8]>,
        initial_film_status: [u8; 8],
        focus_readback: Option<[u8; 8]>,
        start: u8,
    ) -> Fixture {
        let mut usb = Fixture::default();
        usb.statuses.push_back(0);
        if let Some(first) = mounted_precheck {
            usb.receive(8, Some(&first));
        }
        usb.statuses.extend([0, 0]);
        usb.receive(32, Some(&CONFIG_QUERY_RESPONSE));
        usb.statuses.push_back(0x00);
        for _ in 0..9 {
            usb.statuses.extend([0x00, 0x00]);
        }
        usb.statuses.push_back(0x00);
        usb.receive(8, Some(&initial_film_status));
        if mounted_precheck.is_none() {
            usb.statuses.extend([0, 0, 0]);
            if let Some(readback) = focus_readback {
                usb.receive(8, Some(&readback));
            }
        }
        usb.statuses.extend([start, 0x08, 0x00]);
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
    fn mounted_requires_both_exact_readings_and_never_falls_back_to_strip_handling() {
        for wrong in [
            EMPTY_STATUS,
            EMPTY_AFTER_SCAN_STATUS,
            E3_EMPTY_STATUS,
            [0, 0, 0xe3, 0, 0x50, 1, 1, 7],
            SETTLED,
            STARTUP_STATUS,
            LEFT_EXIT_STATUS,
        ]
        .into_iter()
        .chain((0..8).map(|byte| {
            let mut status = MOUNTED_STATUS;
            status[byte] ^= 0x80;
            status
        })) {
            for (first, second, reads) in [(wrong, MOUNTED_STATUS, 1), (MOUNTED_STATUS, wrong, 2)] {
                let mut usb = profile_fixture(Some(first), second, None, 0);
                assert!(
                    acquire_image_bytes(&mut usb, CaptureMode::Mounted, Settings::default())
                        .is_err()
                );
                assert_eq!(
                    usb.commands.iter().filter(|cmd| cmd[0] == 0xdd).count(),
                    reads
                );
                assert_eq!(usb.commands.last().unwrap(), &[0xdd, 0, 0, 0, 8, 0]);
                assert!(!usb.commands.iter().any(|cmd| matches!(cmd[0], 0xd1 | 0x1b)));
                if reads == 1 {
                    assert_eq!(usb.commands.len(), 2);
                }
            }
        }
    }

    #[test]
    fn e3_17_capture_requires_the_same_occupied_gate_before_and_after_setup() {
        use crate::worker::{
            E3_17_EMPTY_STATUS, E3_17_MOUNTED_AFTER_SCAN_STATUS, E3_17_MOUNTED_STATUS,
        };
        let settings = Settings {
            resolution_ppi: 2500,
            ..Settings::default()
        };
        for (gate, other_occupied) in [
            (E3_17_MOUNTED_STATUS, E3_17_MOUNTED_AFTER_SCAN_STATUS),
            (E3_17_MOUNTED_AFTER_SCAN_STATUS, E3_17_MOUNTED_STATUS),
        ] {
            for other in [
                E3_17_EMPTY_STATUS,
                other_occupied,
                E3_MOUNTED_STATUS,
                MOUNTED_STATUS,
                [0, 0, 0xe3, 3, 0x50, 0, 0, 0x17],
            ] {
                for (first, second) in [(other, gate), (gate, other)] {
                    let mut usb = profile_fixture(Some(first), second, None, 2);
                    assert!(acquire_image_bytes(&mut usb, CaptureMode::Mounted, settings).is_err());
                    assert!(!usb.commands.iter().any(|cmd| matches!(cmd[0], 0xd1 | 0x1b)));
                }
            }
            let mut usb = profile_fixture(Some(gate), gate, None, 2);
            let error = acquire_image_bytes(&mut usb, CaptureMode::Mounted, settings).unwrap_err();
            assert!(error.to_string().contains("0x02"));
            assert_eq!(usb.commands.iter().filter(|cmd| cmd[0] == 0xdd).count(), 2);
            assert_eq!(usb.commands.iter().filter(|cmd| cmd[0] == 0x1b).count(), 1);
            assert!(!usb.commands.iter().any(|cmd| cmd[0] == 0xd1));
        }
    }

    #[test]
    fn mounted_status_must_stay_identical_across_profile_setup() {
        for (first, second) in [
            (MOUNTED_STATUS, MOUNTED_AFTER_SCAN_STATUS),
            (MOUNTED_AFTER_SCAN_STATUS, MOUNTED_STATUS),
            (E3_MOUNTED_AFTER_SCAN_STATUS, E3_MOUNTED_STATUS),
            (E3_MOUNTED_STATUS, E3_MOUNTED_AFTER_SCAN_STATUS),
            (MOUNTED_STATUS, E3_MOUNTED_STATUS),
        ] {
            for relative_exposure_percent in [100, 125] {
                let mut usb = profile_fixture(Some(first), second, None, 0);
                let settings = Settings {
                    relative_exposure_percent,
                    ..Settings::default()
                };
                let error =
                    acquire_image_bytes(&mut usb, CaptureMode::Mounted, settings).unwrap_err();
                assert!(error.to_string().contains("changed during setup"));
                assert_eq!(usb.commands.iter().filter(|cmd| cmd[0] == 0xdd).count(), 2);
                assert_eq!(usb.commands.last().unwrap(), &[0xdd, 0, 0, 0, 8, 0]);
                assert!(!usb.commands.iter().any(|cmd| matches!(cmd[0], 0xd1 | 0x1b)));
            }
        }
    }

    #[test]
    fn mounted_rejection_stops_at_the_first_optical_start() {
        let mut usb = profile_fixture(Some(MOUNTED_STATUS), MOUNTED_STATUS, None, 0x02);
        let err =
            acquire_image_bytes(&mut usb, CaptureMode::Mounted, Settings::default()).unwrap_err();
        assert!(err.to_string().contains("0x02"));
        assert_eq!(usb.commands.last().unwrap(), &[0x1b, 0, 0, 0, 1, 0]);
        assert_eq!(usb.commands.iter().filter(|cmd| cmd[0] == 0x1b).count(), 1);
        assert!(!usb.commands.iter().any(|cmd| cmd[0] == 0xd1));
    }

    #[test]
    fn mounted_decodes_a_complete_rgb_frame_without_focus_or_film_motion() {
        for status in [MOUNTED_STATUS, MOUNTED_AFTER_SCAN_STATUS] {
            let mut expected = assert_complete_mounted_frame(status, 100);
            for (index, key) in [(8, 2), (9, 4), (10, 8)] {
                assert_eq!(
                    expected[index],
                    [0x0a, 0, 0, 0, 8, 0, 0x13, 0, 4, 0, key, 0, 100, 0]
                );
                expected[index][12] = 125;
            }
            // Compare the entire command stream, including 0x14, DC and both gate checks.
            assert_eq!(assert_complete_mounted_frame(status, 125), expected);
        }
    }

    fn assert_complete_mounted_frame(
        status: [u8; 8],
        relative_exposure_percent: u8,
    ) -> Vec<Vec<u8>> {
        let settings = Settings {
            relative_exposure_percent,
            ..Settings::default()
        };
        settings.validate(true, None).unwrap();
        let mut usb = profile_fixture(Some(status), status, None, 0);
        // Supply tagged rows through the same bounded bulk reads as the physical profile.
        let rgb = [0x0123u16, 0x4567, 0x89ab];
        let mut line = Vec::new();
        for (tag, value) in [b"RR", b"GG", b"BB"].into_iter().zip(rgb) {
            line.extend_from_slice(tag);
            line.extend(value.to_le_bytes().repeat(usize::from(WIDTH)));
        }
        let mut image = line.into_iter().cycle().take(FRAME_WIRE_BYTES as usize);
        for (len, data) in usb
            .chunks
            .iter_mut()
            .skip_while(|(len, _)| *len != 18)
            .skip(1)
        {
            *data = Some(image.by_ref().take(*len).collect());
        }
        assert_eq!(image.next(), None);
        let data = acquire_image_bytes(&mut usb, CaptureMode::Mounted, settings).unwrap();
        assert!(data.focus.is_none());
        let frame = decode_color_rows(&data.image, WIDTH, HEIGHT).unwrap();
        assert_eq!((frame.width(), frame.height()), (1775, 1196));
        assert_eq!(frame.samples().len(), 6_368_700);
        assert!(
            frame
                .samples()
                .as_chunks::<3>()
                .0
                .iter()
                .all(|&pixel| pixel == rgb)
        );
        assert!(usb.statuses.is_empty());
        assert!(usb.chunks.is_empty());
        let opcodes = usb.commands.iter().map(|cmd| cmd[0]).collect::<Vec<_>>();
        assert_eq!(
            &opcodes[..17],
            &[
                0, 0xdd, 0x0a, 8, 0, 0x0a, 0x0a, 0x0a, 0x0a, 0x0a, 0x0a, 0x0a, 0xdc, 0x15, 0, 0xdd,
                0x1b
            ]
        );
        assert!(!opcodes.contains(&0xd1));
        assert_eq!(opcodes.iter().filter(|&&opcode| opcode == 0x1b).count(), 1);
        assert_eq!(opcodes.iter().filter(|&&opcode| opcode == 0xdd).count(), 2);
        usb.commands
    }

    #[test]
    fn strip_capture_and_focus_reject_the_slide_slot_before_any_d1() {
        for status in [
            MOUNTED_STATUS,
            MOUNTED_AFTER_SCAN_STATUS,
            EMPTY_STATUS,
            EMPTY_AFTER_SCAN_STATUS,
            E3_MOUNTED_STATUS,
            E3_MOUNTED_AFTER_SCAN_STATUS,
            E3_EMPTY_STATUS,
        ] {
            let mut usb = Fixture::default();
            usb.receive(8, Some(&status));
            assert!(focus::read_status(&mut usb).is_err());
            assert_eq!(usb.commands, [[0xdd, 0, 0, 0, 8, 0]]);
            for position in [None, Some(1)] {
                let mut usb = capture_fixture(status, None);
                assert!(
                    acquire_image_bytes(
                        &mut usb,
                        CaptureMode::CurrentGate(position),
                        Settings::default()
                    )
                    .is_err()
                );
                assert!(!usb.commands.iter().any(|cmd| matches!(cmd[0], 0xd1 | 0x1b)));
            }
        }
    }

    #[test]
    fn rejected_optical_start_never_replays_or_transports_the_strip() {
        let mut usb = scan_fixture(SETTLED, Some([0, 0, 0, 1, 30, 0, 0x0d, 1]), 0x02);
        let err = acquire_image_bytes(
            &mut usb,
            CaptureMode::CurrentGate(None),
            Settings::default(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("0x02"));
        assert_eq!(usb.commands.last().unwrap(), &[0x1b, 0, 0, 0, 1, 0]);
        assert_eq!(usb.commands.iter().filter(|cmd| cmd[0] == 0x1b).count(), 1);
        assert_eq!(usb.gates.len(), 3);
    }

    #[test]
    fn default_focus_requires_the_same_ready_strip_before_starting_optics() {
        for readback in [
            [0, 0, 1, 1, 30, 0, 0x0d, 1],
            [0, 0, 0, 2, 30, 0, 0x0d, 1],
            [0, 0, 0, 1, 30, 1, 0x0d, 1],
            [0, 0, 0, 1, 30, 0, 0x4d, 1],
        ] {
            let mut usb = capture_fixture(SETTLED, Some(readback));
            let err = acquire_image_bytes(
                &mut usb,
                CaptureMode::CurrentGate(None),
                Settings::default(),
            )
            .unwrap_err();
            if crate::worker::requires_restart(&readback) {
                assert!(err.to_string().contains("0x4d"));
            }
            assert_eq!(usb.commands.iter().filter(|cmd| cmd[0] == 0xd1).count(), 1);
            assert_eq!(usb.commands.iter().filter(|cmd| cmd[0] == 0xdd).count(), 2);
            assert!(!usb.commands.iter().any(|cmd| cmd[0] == 0x1b));
        }
    }

    #[test]
    fn default_focus_verifies_position_one_without_a_manual_postcheck() {
        let mut usb = capture_fixture(SETTLED, Some([0, 0, 0, 1, 30, 0, 0x0d, 1]));
        let frame = acquire_image_bytes(
            &mut usb,
            CaptureMode::CurrentGate(None),
            Settings::default(),
        )
        .unwrap();
        assert_eq!(frame.image.len(), FRAME_WIRE_BYTES as usize);
        assert!(frame.focus.is_none());
        assert!(usb.statuses.is_empty());
        assert!(usb.chunks.is_empty());
        let setters: Vec<_> = usb.commands.iter().filter(|cmd| cmd[0] == 0xd1).collect();
        assert_eq!(setters, [&[0xd1, 0, 0, 0, 4, 0, 0x10, 1, 0, 0]]);
        assert_eq!(usb.commands.iter().filter(|cmd| cmd[0] == 0xdd).count(), 2);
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
            let frame = acquire_image_bytes(
                &mut usb,
                CaptureMode::CurrentGate(Some(15)),
                Settings::default(),
            )
            .unwrap();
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
    fn fresh_strip_with_final_byte_17_stops_before_optics_on_an_unobserved_readback() {
        let initial = [0, 0, 0, 0, 30, 0, 0x0d, 0x17];
        let unknown = [0, 0, 0, 2, 30, 0, 0x0d, 0x17];
        let mut usb = capture_fixture(initial, Some(unknown));
        assert!(
            acquire_image_bytes(
                &mut usb,
                CaptureMode::CurrentGate(None),
                Settings::default()
            )
            .is_err()
        );
        assert_eq!(usb.commands.iter().filter(|cmd| cmd[0] == 0xd1).count(), 1);
        assert!(!usb.commands.iter().any(|cmd| cmd[0] == 0x1b));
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
            assert!(
                acquire_image_bytes(
                    &mut usb,
                    CaptureMode::CurrentGate(Some(position)),
                    Settings::default()
                )
                .is_err()
            );
            assert!(
                !usb.commands
                    .iter()
                    .any(|cmd| cmd[0] == 0xd1 || cmd[0] == 0x1b)
            );
        }
        for (index, position) in [(2, 14), (3, 15)] {
            let readback = [0, 0, index, position, 30, 0, 0x1d, 0];
            let mut usb = capture_fixture(initial, Some(readback));
            assert!(
                acquire_image_bytes(
                    &mut usb,
                    CaptureMode::CurrentGate(Some(15)),
                    Settings::default()
                )
                .is_err()
            );
            assert_eq!(usb.commands.iter().filter(|cmd| cmd[0] == 0xd1).count(), 1);
            assert!(!usb.commands.iter().any(|cmd| cmd[0] == 0x1b));
        }
    }

    #[test]
    fn typed_setup_preserves_every_measured_configuration_byte() {
        let mut usb = profile_fixture(Some(MOUNTED_STATUS), MOUNTED_STATUS, None, 0x02);
        let settings = capabilities().defaults;
        let err = acquire_image_bytes(&mut usb, CaptureMode::Mounted, settings).unwrap_err();
        assert!(err.to_string().contains("0x02"));
        assert_eq!(
            &usb.commands[2..15],
            &[
                vec![0x0a, 0, 0, 0, 6, 0, 0x95, 0, 0, 0, 0, 0],
                vec![8, 0, 0, 0, 32, 0],
                vec![0; 6],
                vec![0x0a, 0, 0, 0, 8, 0, 0x14, 0, 4, 0, 2, 0, 100, 0],
                vec![0x0a, 0, 0, 0, 8, 0, 0x14, 0, 4, 0, 4, 0, 100, 0],
                vec![0x0a, 0, 0, 0, 8, 0, 0x14, 0, 4, 0, 8, 0, 100, 0],
                vec![0x0a, 0, 0, 0, 8, 0, 0x13, 0, 4, 0, 2, 0, 100, 0],
                vec![0x0a, 0, 0, 0, 8, 0, 0x13, 0, 4, 0, 4, 0, 100, 0],
                vec![0x0a, 0, 0, 0, 8, 0, 0x13, 0, 4, 0, 8, 0, 100, 0],
                vec![
                    0x0a, 0, 0, 0, 14, 0, 0x12, 0, 0x0a, 0, 0x80, 0, 0, 0, 0, 0, 0x78, 0x37, 0x5e,
                    0x25
                ],
                vec![
                    0xdc, 0, 0, 0, 29, 0, 0x79, 0x0b, 0x79, 0x0b, 0x79, 0x0b, 0, 0, 0, 0, 0, 0, 19,
                    19, 19, 4, 0, 0, 0x79, 0x0b, 0, 0, 19, 0, 0, 0, 0, 0, 0
                ],
                vec![
                    0x15, 0, 0, 0, 16, 0, 0, 0x0f, 0xe2, 0x04, 0x80, 0x20, 0x04, 0, 1, 0, 0, 0, 0,
                    0x80, 0x10, 0
                ],
                vec![0; 6],
            ]
        );
    }

    #[test]
    fn captures_the_measured_blocks_and_completes_the_final_read() {
        let mut usb = capture_fixture([0, 0, 0xe1, 0x03, 0, 0, 8, 0], None);
        let frame = acquire_image_bytes(
            &mut usb,
            CaptureMode::CurrentGate(None),
            Settings::default(),
        )
        .unwrap();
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
    fn queue_payload(usb: &mut Fixture, wire: &[u8]) {
        usb.statuses.extend([1, 0]);
        for chunk in wire.chunks(16_384) {
            usb.chunks.push_back((chunk.len(), Some(chunk.to_vec())));
        }
    }

    fn high_resolution_fixture(width: u16, height: u16, first_bad_mask: bool) -> Fixture {
        let mut usb = Fixture::default();
        let gate = if width == 7101 {
            crate::worker::E3_17_MOUNTED_AFTER_SCAN_STATUS
        } else {
            E3_MOUNTED_STATUS
        };
        usb.statuses.push_back(0);
        usb.receive(8, Some(&gate));
        usb.statuses.extend([0, 0]);
        usb.receive(32, Some(&CONFIG_QUERY_RESPONSE));
        usb.statuses.push_back(0);
        usb.statuses.extend([0; 18]);
        usb.statuses.push_back(0);
        usb.receive(8, Some(&gate));
        usb.statuses.extend([0, 0]);
        let mut calibration = Vec::new();
        for _ in 0..35 {
            for tag in [b"RR", b"II", b"GG", b"BB"] {
                calibration.extend_from_slice(tag);
                calibration.extend(1024u16.to_le_bytes().repeat(7185));
            }
        }
        queue_payload(&mut usb, &calibration);
        usb.statuses.push_back(0);
        let mut mask = vec![0x70; 7185];
        mask[..usize::from(width)].fill(0);
        if first_bad_mask {
            mask[0] = 0x70;
        }
        usb.receive(7185, Some(&mask));
        let mut reply = [0; 18];
        reply[..2].copy_from_slice(&width.to_le_bytes());
        reply[2..4].copy_from_slice(&height.to_le_bytes());
        reply[4..6].copy_from_slice(&(2 * width).to_le_bytes());
        usb.receive(18, Some(&reply));
        usb.statuses.push_back(0);
        usb
    }

    #[test]
    fn higher_resolution_stops_on_bad_calibration_short_reads_and_unverified_geometry() {
        let settings = Settings {
            resolution_ppi: 2500,
            ..Settings::default()
        };
        for (height, bad_mask, expected) in [(2392, true, 0x18), (2391, false, 0x0f)] {
            let mut usb = high_resolution_fixture(3550, height, bad_mask);
            assert!(acquire_image_bytes(&mut usb, CaptureMode::Mounted, settings).is_err());
            assert_eq!(usb.commands.last().unwrap()[0], expected);
        }
        let mut usb = high_resolution_fixture(3550, 2392, false);
        usb.chunks[3].1 = Some(vec![0; 16383]);
        assert!(acquire_image_bytes(&mut usb, CaptureMode::Mounted, settings).is_err());
        assert_eq!(usb.commands.last().unwrap()[0], 0x08);
        let mut usb = high_resolution_fixture(3550, 2392, false);
        usb.receive(7102 * 255, None);
        let index = usb.chunks.iter().position(|(n, _)| *n == 18).unwrap() + 1;
        usb.chunks[index].1 = Some(vec![0; 16383]);
        assert!(acquire_image_bytes(&mut usb, CaptureMode::Mounted, settings).is_err());
        assert_eq!(usb.commands.last().unwrap(), &[8, 0, 0, 0, 255, 0]);
    }

    #[test]
    fn higher_resolution_requires_consistent_mounted_status_and_no_other_adjustments() {
        let settings = Settings {
            resolution_ppi: 2500,
            ..Settings::default()
        };
        for (mode, profile) in [
            (CaptureMode::CurrentGate(None), settings),
            (
                CaptureMode::Mounted,
                Settings {
                    relative_exposure_percent: 125,
                    ..settings
                },
            ),
            (
                CaptureMode::Mounted,
                Settings {
                    resolution_ppi: 5001,
                    ..settings
                },
            ),
        ] {
            let mut usb = Fixture::default();
            assert!(acquire_image_bytes(&mut usb, mode, profile).is_err());
            assert!(usb.commands.is_empty());
        }
        for other in [
            E3_MOUNTED_AFTER_SCAN_STATUS,
            E3_EMPTY_STATUS,
            [0, 0, 0xe3, 0, 0x50, 1, 1, 7],
            SETTLED,
        ] {
            for (first, second) in [(other, E3_MOUNTED_STATUS), (E3_MOUNTED_STATUS, other)] {
                let mut usb = profile_fixture(Some(first), second, None, 2);
                assert!(acquire_image_bytes(&mut usb, CaptureMode::Mounted, settings).is_err());
                assert!(!usb.commands.iter().any(|cmd| matches!(cmd[0], 0xd1 | 0x1b)));
                assert!(!usb.high_resolution);
            }
        }
        let mut baseline = profile_fixture(Some(E3_MOUNTED_STATUS), E3_MOUNTED_STATUS, None, 2);
        let _ = acquire_image_bytes(&mut baseline, CaptureMode::Mounted, Settings::default())
            .unwrap_err();
        assert!(!baseline.high_resolution);
        let mut higher = profile_fixture(
            Some(E3_MOUNTED_AFTER_SCAN_STATUS),
            E3_MOUNTED_AFTER_SCAN_STATUS,
            None,
            2,
        );
        let _ = acquire_image_bytes(&mut higher, CaptureMode::Mounted, settings).unwrap_err();
        assert_eq!(baseline.commands[13][0], 0x15);
        baseline.commands[13][8..10].copy_from_slice(&2500u16.to_le_bytes());
        assert_eq!(higher.commands, baseline.commands);
        assert!(higher.high_resolution);
    }

    #[test]
    fn mounted_5000_ppi_requires_one_sensor_span_and_exact_reported_geometry() {
        let settings = Settings {
            resolution_ppi: 5000,
            ..Settings::default()
        };
        for (word, value) in [
            (0, 7100u16),
            (0, 7102),
            (1, 4783),
            (1, 4785),
            (2, 14200),
            (2, 14204),
        ] {
            let mut usb = high_resolution_fixture(7101, 4784, false);
            let reply = usb
                .chunks
                .iter_mut()
                .find(|(n, _)| *n == 18)
                .unwrap()
                .1
                .as_mut()
                .unwrap();
            reply[2 * word..2 * word + 2].copy_from_slice(&value.to_le_bytes());
            assert!(acquire_image_bytes(&mut usb, CaptureMode::Mounted, settings).is_err());
            assert_eq!(usb.commands.last().unwrap()[0], 0x0f);
            assert_eq!(usb.commands.iter().filter(|cmd| cmd[0] == 0x1b).count(), 1);
        }
        for (index, replacement) in [(0, 0x70), (7101, 0), (7101, 0x71), (32, 0x70)] {
            let mut usb = high_resolution_fixture(7101, 4784, false);
            let mask = usb
                .chunks
                .iter_mut()
                .find(|(n, _)| *n == 7185)
                .unwrap()
                .1
                .as_mut()
                .unwrap();
            mask[index] = replacement;
            if index == 32 {
                // A second span with the correct overall count is still unverified.
                mask[7101] = 0;
            }
            assert!(acquire_image_bytes(&mut usb, CaptureMode::Mounted, settings).is_err());
            assert_eq!(usb.commands.last().unwrap()[0], 0x18);
            assert_eq!(usb.commands.iter().filter(|cmd| cmd[0] == 0x1b).count(), 1);
        }
    }

    #[test]
    fn full_mounted_high_resolution_frames_preserve_samples_and_shading() {
        for (ppi, width, height, count) in [
            (2500u16, 3550u16, 2392u16, 25_474_800),
            (5000, 7101, 4784, 101_913_552),
        ] {
            let mut usb = high_resolution_fixture(width, height, false);
            let mut line = Vec::new();
            for (tag, word) in [(b"GG", 0x4567u16), (b"BB", 0x89ab), (b"RR", 0x0123)] {
                line.extend_from_slice(tag);
                line.extend(word.to_le_bytes().repeat(usize::from(width)));
            }
            let mut remaining = usize::from(height);
            while remaining > 0 {
                let n = remaining.min(85);
                queue_payload(&mut usb, &line.repeat(n));
                remaining -= n;
            }
            let settings = Settings {
                resolution_ppi: u32::from(ppi),
                ..Settings::default()
            };
            let output = acquire_image_bytes(&mut usb, CaptureMode::Mounted, settings).unwrap();
            let frame = decode_color_rows(&output.image, output.width, output.height).unwrap();
            assert_eq!(
                (frame.width(), frame.height()),
                (u32::from(width), u32::from(height))
            );
            assert_eq!(output.shading.unwrap().columns().len(), usize::from(width));
            assert_eq!(frame.samples().len(), count);
            assert!(
                frame
                    .samples()
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .all(|&pixel| pixel == [0x0123, 0x4567, 0x89ab])
            );
            assert_eq!(usb.commands[13][0], 0x15);
            assert_eq!(usb.commands[13][8..10], ppi.to_le_bytes());
            assert!(usb.high_resolution);
            assert!(usb.statuses.is_empty());
            assert!(usb.chunks.is_empty());
            assert!(!usb.commands.iter().any(|cmd| cmd[0] == 0xd1));
            assert_eq!(usb.commands.iter().filter(|cmd| cmd[0] == 0x1b).count(), 1);
            assert_eq!(usb.commands.iter().filter(|cmd| cmd[0] == 0xdd).count(), 2);
        }
    }
    #[test]
    fn infrared_requires_settled_strip_and_one_verified_focus() {
        let focused = [0, 0, 0, 1, 30, 0, 0x0d, 1];
        for wrong in [
            STARTUP_STATUS,
            MOUNTED_STATUS,
            EMPTY_STATUS,
            LEFT_EXIT_STATUS,
            [0, 0, 0, 1, 30, 0, 0x4d, 1],
        ] {
            let mut usb = scan_fixture(wrong, Some(focused), 2);
            assert!(
                acquire_image_bytes(&mut usb, CaptureMode::InfraredStrip, Settings::default())
                    .is_err()
            );
            assert!(!usb.commands.iter().any(|cmd| matches!(cmd[0], 0xd1 | 0x1b)));
        }
        let mut usb = scan_fixture(SETTLED, Some([0, 0, 1, 1, 30, 0, 0x0d, 1]), 2);
        assert!(
            acquire_image_bytes(&mut usb, CaptureMode::InfraredStrip, Settings::default()).is_err()
        );
        assert!(!usb.commands.iter().any(|cmd| cmd[0] == 0x1b));
        let mut baseline = scan_fixture(SETTLED, Some(focused), 2);
        assert!(
            acquire_image_bytes(
                &mut baseline,
                CaptureMode::CurrentGate(Some(1)),
                Settings::default()
            )
            .is_err()
        );
        let mut infrared = scan_fixture(SETTLED, Some(focused), 2);
        assert!(
            acquire_image_bytes(
                &mut infrared,
                CaptureMode::InfraredStrip,
                Settings::default()
            )
            .is_err()
        );
        let payload = baseline
            .commands
            .iter_mut()
            .find(|cmd| cmd[0] == 0x15)
            .unwrap();
        assert_eq!(payload[6 + 4], 0x80);
        payload[6 + 4] = 0x90;
        assert_eq!(baseline.commands, infrared.commands);
        assert_eq!(
            infrared
                .commands
                .iter()
                .filter(|cmd| cmd[0] == 0x1b)
                .count(),
            1
        );
        assert_eq!(
            infrared
                .commands
                .iter()
                .filter(|cmd| cmd[0] == 0xd1)
                .collect::<Vec<_>>(),
            [&[0xd1, 0, 0, 0, 4, 0, 0x10, 1, 0, 0]]
        );
    }

    #[test]
    fn infrared_strip_preserves_all_tagged_samples_across_transfer_boundaries() {
        let mut usb = capture_fixture(SETTLED, Some([0, 0, 0, 1, 30, 0, 0x0d, 1]));
        let index = usb.chunks.iter().position(|(n, _)| *n == 18).unwrap();
        usb.chunks.truncate(index + 1);
        usb.statuses.truncate(usb.statuses.len() - 15 * 3);
        let mut rows = Vec::new();
        for (tag, value) in [
            (b"RR", 0x0123u16),
            (b"GG", 0x4567),
            (b"BB", 0x89ab),
            (b"II", 0xcdef),
        ] {
            rows.extend_from_slice(tag);
            rows.extend(value.to_le_bytes().repeat(1775));
        }
        let payload = rows.repeat(1196);
        assert_eq!(payload.len(), 16992768);
        for block in payload.chunks(255 * 3552) {
            queue_payload(&mut usb, block);
        }
        usb.statuses.push_back(0);
        usb.receive(8, Some(&SETTLED));
        let data =
            acquire_image_bytes(&mut usb, CaptureMode::InfraredStrip, Settings::default()).unwrap();
        assert_eq!(data.image, payload);
        let frame = decode_rows(&data.image, WIDTH, HEIGHT, true).unwrap();
        assert_eq!(frame.samples().len(), 6368700);
        assert!(
            frame
                .samples()
                .as_chunks::<3>()
                .0
                .iter()
                .all(|&rgb| rgb == [0x0123, 0x4567, 0x89ab])
        );
        let ir = frame.infrared_samples().unwrap();
        assert_eq!(ir.len(), 2122900);
        assert!(ir.iter().all(|&value| value == 0xcdef));
        let focus = data.focus.unwrap();
        assert_eq!(focus.before_scan.current, 1);
        assert_eq!(focus.after_scan.unwrap().current, 0);
        assert_eq!(
            usb.commands
                .iter()
                .filter(|cmd| **cmd == [8, 0, 0, 0, 255, 0])
                .count(),
            18
        );
        assert_eq!(
            usb.commands
                .iter()
                .filter(|cmd| **cmd == [8, 0, 0, 0, 194, 0])
                .count(),
            1
        );
        assert_eq!(usb.commands.iter().filter(|cmd| cmd[0] == 0x1b).count(), 1);
        assert!(usb.statuses.is_empty() && usb.chunks.is_empty());
    }

    #[test]
    fn infrared_rows_reject_missing_duplicate_or_unknown_tags() {
        let wire = b"IIaaRRbbBBccGGdd";
        assert!(decode_rows(wire, 1, 1, true).is_ok());
        assert!(decode_rows(&wire[..12], 1, 1, true).is_err());
        assert!(decode_rows(b"RRaaRRbbBBccGGdd", 1, 1, true).is_err());
        assert!(decode_rows(b"XXaaRRbbBBccGGdd", 1, 1, true).is_err());
        assert!(decode_rows(&wire[..12], 1, 1, false).is_err());
    }

    fn strip_mode(focus: u8) -> CaptureMode {
        CaptureMode::HighResolutionStrip {
            expected_index: 0,
            focus,
        }
    }

    fn high_resolution_strip_profile() -> Settings {
        Settings {
            resolution_ppi: 5000,
            ..Settings::default()
        }
    }

    fn high_resolution_strip_start(position: u8, status: u8) -> Fixture {
        let mut usb = Fixture::default();
        let initial = [0, 0, 0, 0, 30, 0, 0x0d, 0x17];
        usb.statuses.push_back(0);
        usb.receive(8, Some(&initial));
        usb.statuses.extend([0, 0]);
        usb.receive(32, Some(&CONFIG_QUERY_RESPONSE));
        usb.statuses.push_back(0);
        usb.statuses.extend([0; 18]);
        usb.statuses.push_back(0);
        usb.receive(8, Some(&initial));
        usb.statuses.extend([0; 3]);
        usb.receive(8, Some(&[0, 0, 0, position, 30, 0, 0x0d, 0x17]));
        usb.statuses.push_back(status);
        usb
    }

    fn high_resolution_strip_calibration(width: u16, height: u16) -> Fixture {
        let mut usb = high_resolution_strip_start(1, 0);
        usb.statuses.push_back(0);
        let mut calibration = Vec::new();
        for _ in 0..35 {
            for tag in [b"RR", b"GG", b"BB", b"II"] {
                calibration.extend_from_slice(tag);
                calibration.extend(2111u16.to_le_bytes().repeat(7185));
            }
        }
        queue_payload(&mut usb, &calibration);
        usb.statuses.push_back(0);
        let mut mask = vec![0x70; 7185];
        mask[35..35 + width as usize].fill(0);
        usb.receive(7185, Some(&mask));
        let geometry = [width, height, width * 2].map(u16::to_le_bytes);
        let mut reply = [0; 18];
        reply[..6].copy_from_slice(geometry.as_flattened());
        usb.receive(18, Some(&reply));
        usb.statuses.push_back(0);
        usb
    }

    #[test]
    fn high_resolution_strip_rejects_mismatches_before_exposure() {
        for p in 0..=u8::MAX {
            if matches!(p, 1 | 8) {
                continue;
            }
            let mut usb = Fixture::default();
            assert!(
                acquire_image_bytes(&mut usb, strip_mode(p), high_resolution_strip_profile())
                    .is_err()
            );
            assert!(usb.commands.is_empty());
        }
        for settings in [
            Settings::default(),
            Settings {
                resolution_ppi: 2500,
                ..Settings::default()
            },
            Settings {
                relative_exposure_percent: 125,
                ..high_resolution_strip_profile()
            },
        ] {
            let mut usb = Fixture::default();
            assert!(acquire_image_bytes(&mut usb, strip_mode(1), settings).is_err());
            assert!(usb.commands.is_empty());
        }
        for p in [1, 8] {
            for index in [0, 2, 3] {
                for byte in 0..8 {
                    let mut usb = high_resolution_strip_start(p, 2);
                    usb.chunks[index].1.as_mut().unwrap()[byte] ^= 1;
                    assert!(
                        acquire_image_bytes(
                            &mut usb,
                            strip_mode(p),
                            high_resolution_strip_profile()
                        )
                        .is_err()
                    );
                    assert!(usb.commands.iter().all(|c| c[0] != 0x1b));
                    assert_eq!(
                        usb.commands.iter().filter(|c| c[0] == 0xd1).count(),
                        usize::from(index == 3)
                    );
                }
            }
        }
    }

    #[test]
    fn high_resolution_strip_matches_the_fixed_mounted_profile_plus_one_focus_only() {
        let gate = crate::worker::E3_17_MOUNTED_AFTER_SCAN_STATUS;
        let mut reference = profile_fixture(Some(gate), gate, None, 2);
        let _ = acquire_image_bytes(
            &mut reference,
            CaptureMode::Mounted,
            high_resolution_strip_profile(),
        )
        .unwrap_err();
        for p in [1, 8] {
            let mut usb = high_resolution_strip_start(p, 2);
            let error =
                acquire_image_bytes(&mut usb, strip_mode(p), high_resolution_strip_profile())
                    .unwrap_err();
            assert!(error.to_string().contains("0x02"));
            assert!(usb.high_resolution);
            let mut expected = reference.commands.clone();
            let start = expected.pop().unwrap();
            assert_eq!(start, [0x1b, 0, 0, 0, 1, 0]);
            expected.extend([
                vec![0xd1, 0, 0, 0, 4, 0, 0x10, p, 0, 0],
                vec![0; 6],
                vec![0xdd, 0, 0, 0, 8, 0],
                start,
            ]);
            assert_eq!(usb.commands, expected);
            assert!(usb.statuses.is_empty() && usb.chunks.is_empty());
        }
    }

    #[test]
    fn high_resolution_strip_rejects_bad_calibration_dimensions_and_short_reads() {
        for (w, h, opcode) in [(7100, 4784, 0x18), (7101, 4783, 0x0f), (7101, 4784, 0x08)] {
            let mut usb = high_resolution_strip_calibration(w, h);
            if opcode == 0x08 {
                usb.statuses.extend([1, 0]);
                usb.chunks.push_back((16384, Some(vec![0; 16383])));
            }
            assert!(
                acquire_image_bytes(&mut usb, strip_mode(1), high_resolution_strip_profile())
                    .is_err()
            );
            assert_eq!(usb.commands.last().unwrap()[0], opcode);
            assert_eq!(usb.commands.iter().filter(|c| c[0] == 0x1b).count(), 1);
            assert_eq!(usb.commands.iter().filter(|c| c[0] == 0xd1).count(), 1);
        }
    }

    #[test]
    fn high_resolution_strip_busy_image_block_never_replays_or_opens_its_gate() {
        for successful in [0u32, 1, 2] {
            let mut usb = high_resolution_strip_calibration(7101, 4784);
            for _ in 0..successful {
                usb.receive(255 * 14204, None);
            }
            usb.statuses.push_back(8);
            let start = std::time::Instant::now();
            let e = acquire_image_bytes(&mut usb, strip_mode(1), high_resolution_strip_profile())
                .unwrap_err();
            assert!(start.elapsed() >= STRIP_BLOCK_PAUSE * successful);
            assert!(
                e.to_string()
                    .contains(&format!("after {} of 14352 channel rows", successful * 255))
            );
            assert!(
                e.to_string()
                    .contains("Command 0x08 returned status 0x08, expected 0x01")
            );
            assert_eq!(usb.commands.iter().filter(|c| c[0] == 0xd1).count(), 1);
            assert_eq!(usb.commands.iter().filter(|c| c[0] == 0x1b).count(), 1);
            assert_eq!(
                usb.commands
                    .iter()
                    .filter(|c| c[0] == 0x08 && c[4] == 255)
                    .count(),
                successful as usize + 1
            );
            assert_eq!(
                usb.gates
                    .iter()
                    .filter(|q| q[4..] == (255u32 * 14204).to_le_bytes())
                    .count(),
                successful as usize
            );
            assert_eq!(usb.commands.last().unwrap(), &[8, 0, 0, 0, 255, 0]);
            assert!(usb.statuses.is_empty() && usb.chunks.is_empty());
        }
    }
    #[test]
    fn high_resolution_strip_full_synthetic_image_has_one_start_one_focus_and_exact_geometry() {
        let mut usb = high_resolution_strip_calibration(7101, 4784);
        let mut lines = Vec::new();
        for (tag, word) in [(b"GG", 0x4567u16), (b"BB", 0x89ab), (b"RR", 0x0123)] {
            lines.extend_from_slice(tag);
            lines.extend(word.to_le_bytes().repeat(7101));
        }
        let mut remaining = 4784;
        while remaining > 0 {
            let n = remaining.min(85);
            queue_payload(&mut usb, &lines.repeat(n));
            remaining -= n;
        }
        usb.statuses.push_back(0);
        usb.receive(8, Some(&[0, 0, 0, 0, 30, 0, 0x0d, 0x17]));
        let started = std::time::Instant::now();
        let result =
            acquire_image_bytes(&mut usb, strip_mode(1), high_resolution_strip_profile()).unwrap();
        assert!(started.elapsed() >= STRIP_BLOCK_PAUSE * 57);
        assert_eq!(
            usb.commands
                .iter()
                .filter(|c| c[0] == 8 && c[4] == 255)
                .count(),
            56
        );
        assert_eq!(
            usb.commands
                .iter()
                .filter(|c| c[0] == 8 && c[4] == 72)
                .count(),
            1
        );
        assert_eq!((result.width, result.height), (7101, 4784));
        assert_eq!(result.shading.as_ref().unwrap().columns().len(), 7101);
        let verified = result.focus.unwrap();
        assert_eq!(verified.before_scan.current, 1);
        assert_eq!(verified.after_scan.unwrap().current, 0);
        assert_eq!(usb.commands.iter().filter(|c| c[0] == 0xd1).count(), 1);
        assert_eq!(usb.commands.iter().filter(|c| c[0] == 0x1b).count(), 1);
        assert_eq!(usb.commands.iter().filter(|c| c[0] == 0xdd).count(), 4);
        assert!(usb.statuses.is_empty() && usb.chunks.is_empty());
        let img = decode_color_rows(&result.image, result.width, result.height).unwrap();
        assert_eq!(img.samples().len(), 101_913_552);
        assert!(
            img.samples()
                .as_chunks::<3>()
                .0
                .iter()
                .all(|v| *v == [0x0123, 0x4567, 0x89ab])
        );
    }
}
