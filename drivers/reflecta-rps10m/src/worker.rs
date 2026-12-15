//! Versioned JSON header and optional packed RGB16LE plane for the driver process.
#[cfg(feature = "device")]
use crate::{acquisition, film_transport::FilmDirection, transport::Scanner};
use crate::{
    acquisition::CurrentFrame,
    calibration::ShadingCalibration,
    controls::{Settings, geometry, high_resolution_strip_capabilities},
    focus::{FocusStatus, FocusVerification},
};
use scanner_interface::RawFrame;
use serde::{Deserialize, Serialize};
use std::io;
#[cfg(feature = "device")]
use std::io::{BufRead, Write};

pub const PROTOCOL: u32 = 1;
/// Exact DD response observed with the front slot occupied and the strip path clear.
pub const MOUNTED_STATUS: [u8; 8] = [0, 0, 0, 0, 0x50, 0, 1, 1];
/// Exact DD response observed after scanning with the slide still in the slot.
pub const MOUNTED_AFTER_SCAN_STATUS: [u8; 8] = [0, 0, 0, 3, 0x50, 0, 1, 1];
/// Exact DD response observed with both paths empty on the same unit.
pub const EMPTY_STATUS: [u8; 8] = [0, 0, 0, 0, 0x50, 0, 0, 1];
/// Exact DD response after removing the scanned slide.
pub const EMPTY_AFTER_SCAN_STATUS: [u8; 8] = [0, 0, 0, 3, 0x50, 0, 0, 1];
/// Alternate gate readings observed after a restart on firmware 1.70.
pub const E3_MOUNTED_STATUS: [u8; 8] = [0, 0, 0xe3, 0, 0x50, 0, 1, 7];
pub const E3_MOUNTED_AFTER_SCAN_STATUS: [u8; 8] = [0, 0, 0xe3, 3, 0x50, 0, 1, 7];
pub const E3_EMPTY_STATUS: [u8; 8] = [0, 0, 0xe3, 0, 0x50, 0, 0, 7];
/// Exact paired readings with a different final byte after a separate restart.
pub const E3_17_MOUNTED_STATUS: [u8; 8] = [0, 0, 0xe3, 0, 0x50, 0, 1, 0x17];
pub const E3_17_MOUNTED_AFTER_SCAN_STATUS: [u8; 8] = [0, 0, 0xe3, 3, 0x50, 0, 1, 0x17];
pub const E3_17_EMPTY_STATUS: [u8; 8] = [0, 0, 0xe3, 0, 0x50, 0, 0, 0x17];
/// Observed at relative index zero only, before focus or movement.
const INSERTED_STRIP_07: [u8; 8] = [0, 0, 0, 0, 30, 0, 0x0d, 7];
/// The same strip after one focus request at the original relative index.
const FOCUSED_STRIP_07: [u8; 8] = [0, 0, 0, 1, 30, 0, 0x0d, 7];
/// A newly inserted strip after the E3/17 slide session. No later index implied.
pub(crate) const INSERTED_STRIP_17: [u8; 8] = [0, 0, 0, 0, 30, 0, 0x0d, 0x17];
/// The same strip after an explicit focus request of 1, at relative index 0.
const FOCUSED_STRIP_17: [u8; 8] = [0, 0, 0, 1, 30, 0, 0x0d, 0x17];
/// A loaded strip reported this unsettled state after restart.
pub const STARTUP_STATUS: [u8; 8] = [0, 0, 0, 0, 30, 1, 0x0d, 1];
/// Earlier current-gate observation with film extending from the left exit.
pub const LEFT_EXIT_STATUS: [u8; 8] = [0, 0, 0xe1, 3, 0, 0, 8, 0];

/// Match only the complete responses observed with the front-mounted slide.
pub fn is_mounted_slide(status: &[u8; 8]) -> bool {
    matches!(
        *status,
        MOUNTED_STATUS
            | MOUNTED_AFTER_SCAN_STATUS
            | E3_MOUNTED_STATUS
            | E3_MOUNTED_AFTER_SCAN_STATUS
            | E3_17_MOUNTED_STATUS
            | E3_17_MOUNTED_AFTER_SCAN_STATUS
    )
}

/// Match the measured empty gate independently of all strip and slide profiles.
pub fn is_empty_gate(status: &[u8; 8]) -> bool {
    matches!(
        *status,
        EMPTY_STATUS
            | EMPTY_AFTER_SCAN_STATUS
            | E3_EMPTY_STATUS
            | E3_17_EMPTY_STATUS
            | [0, 0, 4, 3, 30, 0, 0x24, 0]
    )
}

/// The observed fault flag persisted after a rejected optical start.
pub fn requires_restart(status: &[u8; 8]) -> bool {
    status[6] == 0x4d
}

/// Match the settled strip profile used by the device's movement and focus guards.
/// The index is relative. Bits 0 and 2 indicate medium and strip carrier. The
/// remaining measured flags vary independently with the strip position.
pub fn is_loaded_strip(status: &[u8; 8]) -> bool {
    matches!(
        *status,
        INSERTED_STRIP_07 | FOCUSED_STRIP_07 | INSERTED_STRIP_17 | FOCUSED_STRIP_17
    ) || matches!(status, [0, 0, _, focus, 30, 0, flags, 0 | 1] if *focus <= 30 && flags & !0x38 == 0x05)
}

/// Observed on the last full exposure of two differently cut strips. The
/// film is still loaded and can be imaged. Do not infer a remaining count.
pub fn possible_strip_end(status: &[u8; 8]) -> bool {
    is_loaded_strip(status) && status[6] == 0x35
}

/// Relative index only when the complete status matches a settled strip.
pub fn settled_strip_index(status: &[u8; 8]) -> Option<u8> {
    is_loaded_strip(status).then_some(status[2])
}

/// Only this exact idle state is eligible for the separate 5,000 ppi
/// strip operation. No other focus, index, or flag combination is implied.
pub fn high_resolution_strip_index(status: &[u8; 8]) -> Option<u8> {
    (*status == INSERTED_STRIP_17).then_some(status[2])
}

pub fn validate_high_resolution_strip(expected_index: u8, focus: u8) -> io::Result<()> {
    if expected_index != INSERTED_STRIP_17[2]
        || !high_resolution_strip_capabilities()
            .focus_positions
            .contains(&focus)
    {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "The 5000 ppi strip profile requires the measured starting index and explicit focus 1 or 8.",
        ));
    }
    Ok(())
}

fn verify_high_resolution_focus(
    expected_index: u8,
    focus: u8,
    reading: Option<&FocusVerification>,
) -> io::Result<()> {
    validate_high_resolution_strip(expected_index, focus)?;
    let before = FocusStatus {
        current: focus,
        minimum: 1,
        maximum: 30,
        relative_index: expected_index,
    };
    let after = FocusStatus {
        current: 0,
        ..before
    };
    if !reading.is_some_and(|f| {
        f.requested == focus
            && f.before_scan == before
            && f.after_scan.as_ref() == Ok(&after)
            && f.release_warning.is_none()
    }) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The high-resolution strip readback did not confirm the requested focus, index and release.",
        ));
    }
    Ok(())
}

/// Recognize only the legacy protocol 1 busy response to a read-only DD request.
/// This provides no evidence about the outcome of a capture or movement.
pub fn is_post_capture_busy(error: &io::Error) -> bool {
    error.to_string() == "Command 0xdd returned status 0x08, expected 0x01"
}

#[cfg(feature = "device")]
const MAX_REQUEST: u64 = 4096;
const MAX_HEADER: usize = 1 << 20;

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    #[serde(deserialize_with = "without_arguments")]
    Identify,
    #[serde(deserialize_with = "without_arguments")]
    Status,
    Capture {
        focus: Option<u8>,
    },
    /// Single-shot bench experiment for an operator-confirmed mounted slide.
    #[serde(deserialize_with = "without_arguments")]
    CaptureMounted,
    /// One RGB16 + IR16 strip capture at the measured fixed settings.
    #[serde(deserialize_with = "without_arguments")]
    CaptureInfraredStrip,
    /// One RGB16 exposure at the manually selected focus on a stationary strip.
    CaptureHighResolutionStrip {
        expected_index: u8,
        focus: u8,
    },
    /// Explicit controls are checked against the installed worker's capabilities.
    CaptureConfigured {
        mounted_slide: bool,
        focus: Option<u8>,
        settings: Settings,
    },
    Focus {
        position: Option<u8>,
    },
    Move {
        next: bool,
    },
    /// A single forward step from an expected, settled strip index.
    AdvanceFrom {
        expected_index: u8,
    },
    /// One fine movement at a specific settled strip index.
    NudgeFrom {
        expected_index: u8,
        next: bool,
        steps: u8,
    },
    Nudge {
        next: bool,
        steps: u8,
    },
}

// Internally tagged unit variants otherwise discard unknown parameters.
fn without_arguments<'de, D: serde::Deserializer<'de>>(data: D) -> Result<(), D::Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Empty {}
    Empty::deserialize(data).map(|_| ())
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request<'a> {
    pub protocol: u32,
    pub location: &'a str,
    pub operation: Command,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Reply {
    Identity {
        firmware: String,
    },
    Status {
        raw: [u8; 8],
    },
    Focus {
        reading: FocusStatus,
    },
    Motion {
        before: [u8; 8],
        after: [u8; 8],
        confirmed: bool,
    },
    Capture(Capture),
    Error {
        message: String,
    },
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Capture {
    width: u32,
    height: u32,
    dpi: u32,
    shading: Option<Shading>,
    focus: Option<FocusVerification>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    infrared_samples: Option<u32>,
}

#[derive(Debug, Deserialize, Serialize)]
struct Shading {
    targets: [f64; 3],
    columns: Vec<[f64; 3]>,
}

impl Capture {
    pub fn decode(self, plane: &[u8]) -> io::Result<CurrentFrame> {
        if self.dpi != 1250 && (self.shading.is_none() || self.focus.is_some()) {
            return Err(io::Error::other(
                "Expected calibrated mounted slide data without strip focus.",
            ));
        }
        self.decode_samples(plane)
    }

    /// Keep a focused strip distinct from a mounted slide of identical geometry.
    pub fn decode_high_resolution_strip(
        self,
        plane: &[u8],
        expected_index: u8,
        focus: u8,
    ) -> io::Result<CurrentFrame> {
        if self.dpi != high_resolution_strip_capabilities().settings.resolution_ppi
            || self.infrared_samples.is_some()
            || self.shading.is_none()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Expected a calibrated 5000 ppi strip frame with only RGB16 samples.",
            ));
        }
        verify_high_resolution_focus(expected_index, focus, self.focus.as_ref())?;
        self.decode_samples(plane)
    }

    fn decode_samples(self, plane: &[u8]) -> io::Result<CurrentFrame> {
        if (self.width, self.height) != geometry(self.dpi)? {
            return Err(io::Error::other(
                "The driver returned an unsupported image geometry.",
            ));
        }
        let shading = self
            .shading
            .map(|calibration| {
                if calibration.columns.len() != self.width as usize {
                    return Err(io::Error::other(
                        "Unexpected number of calibration columns.",
                    ));
                }
                ShadingCalibration::from_means(calibration.targets, calibration.columns)
                    .ok_or_else(|| io::Error::other("Invalid display calibration."))
            })
            .transpose()?;
        let frame = if let Some(count) = self.infrared_samples {
            let profile = crate::controls::infrared_capabilities();
            if self.dpi != profile.resolution_ppi
                || count != self.width * self.height
                || plane.len() != count as usize * 8
                || !self.focus.as_ref().is_some_and(|f| {
                    f.requested == profile.focus && f.before_scan.current == profile.focus
                })
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "The infrared strip reply does not match the measured profile.",
                ));
            }
            let (rgb, ir) = plane.split_at(count as usize * 6);
            let samples = ir
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes)
                .collect();
            RawFrame::from_le_rgb16(self.width, self.height, rgb)?.with_infrared(samples)?
        } else {
            RawFrame::from_le_rgb16(self.width, self.height, plane)?
        };
        Ok(CurrentFrame {
            frame,
            dpi: self.dpi,
            shading,
            focus: self.focus,
        })
    }
}

pub fn decode_reply(bytes: &[u8]) -> io::Result<(Reply, &[u8])> {
    let end = bytes
        .iter()
        .take(MAX_HEADER)
        .position(|byte| *byte == b'\n')
        .ok_or_else(|| io::Error::other("Missing scanner driver reply header."))?;
    let raw = &bytes[end + 1..];
    let reply: Reply = serde_json::from_slice(&bytes[..end]).map_err(io::Error::other)?;
    match reply {
        Reply::Error { message } => Err(io::Error::other(message)),
        Reply::Capture(_) => Ok((reply, raw)),
        _ if raw.is_empty() => Ok((reply, raw)),
        _ => Err(io::Error::other("Unexpected scanner driver reply payload.")),
    }
}

#[cfg(feature = "device")]
pub fn run(input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    let mut line = Vec::new();
    input.take(MAX_REQUEST).read_until(b'\n', &mut line)?;
    let result = if line.ends_with(b"\n") {
        serde_json::from_slice(&line)
            .map_err(io::Error::other)
            .and_then(handle)
    } else {
        Err(io::Error::other(
            "Missing or oversized scanner driver request.",
        ))
    };
    let (reply, frame) = match result {
        Ok(result) => result,
        Err(error) => (
            Reply::Error {
                message: error.to_string(),
            },
            None,
        ),
    };
    write_reply(&mut output, reply, frame)
}

#[cfg(feature = "device")]
fn write_reply(mut output: impl Write, reply: Reply, frame: Option<RawFrame>) -> io::Result<()> {
    serde_json::to_writer(&mut output, &reply).map_err(io::Error::other)?;
    output.write_all(b"\n")?;
    if let Some(frame) = frame {
        for plane in [Some(frame.samples()), frame.infrared_samples()]
            .into_iter()
            .flatten()
        {
            for chunk in plane.chunks(4096) {
                let bytes: Vec<_> = chunk
                    .iter()
                    .flat_map(|sample| sample.to_le_bytes())
                    .collect();
                output.write_all(&bytes)?;
            }
        }
    }
    output.flush()
}

#[cfg(feature = "device")]
fn direction(next: bool) -> FilmDirection {
    if next {
        FilmDirection::Next
    } else {
        FilmDirection::Previous
    }
}

#[cfg(feature = "device")]
fn handle(request: Request<'_>) -> io::Result<(Reply, Option<RawFrame>)> {
    if request.protocol != PROTOCOL {
        return Err(io::Error::other(
            "Unsupported scanner worker protocol version.",
        ));
    }
    if let Command::CaptureConfigured {
        mounted_slide,
        focus,
        settings,
    } = request.operation
    {
        settings.validate(mounted_slide, focus)?;
    }
    if let Command::CaptureHighResolutionStrip {
        expected_index,
        focus,
    } = request.operation
    {
        validate_high_resolution_strip(expected_index, focus)?;
    }
    if let Command::NudgeFrom { steps, .. } = request.operation {
        crate::film_nudge::require_step_count(steps)?;
    }
    let scanner = Scanner::open_at(request.location)?.identify()?;
    if !scanner.supports_measured_profile() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "No acquisition profile for this scanner and firmware.",
        ));
    }
    let reply = match request.operation {
        Command::Identify => {
            let firmware = scanner.identity().identity.revision.to_owned();
            scanner.release()?;
            Reply::Identity { firmware }
        }
        Command::Status => Reply::Status {
            raw: scanner.film_status()?,
        },
        Command::Focus { position } => Reply::Focus {
            reading: if let Some(position) = position {
                scanner.set_focus(position)?
            } else {
                scanner.focus_status()?
            },
        },
        Command::Move { next } => motion_reply(
            scanner
                .move_film(direction(next))
                .map_err(io::Error::other)?,
        ),
        Command::AdvanceFrom { expected_index } => motion_reply(
            scanner
                .advance_from(expected_index)
                .map_err(io::Error::other)?,
        ),
        Command::Nudge { next, steps } => nudge_reply(
            scanner
                .nudge_film_steps(direction(next), steps)
                .map_err(io::Error::other)?,
        ),
        Command::NudgeFrom {
            expected_index,
            next,
            steps,
        } => nudge_reply(
            scanner
                .nudge_from(expected_index, direction(next), steps)
                .map_err(io::Error::other)?,
        ),
        Command::Capture { focus } => {
            return acquisition::capture_current_frame_with_focus(scanner, focus)
                .map(capture_reply);
        }
        Command::CaptureHighResolutionStrip {
            expected_index,
            focus,
        } => {
            let frame = acquisition::capture_high_resolution_strip(scanner, expected_index, focus)?;
            verify_high_resolution_focus(expected_index, focus, frame.focus.as_ref())?;
            return Ok(capture_reply(frame));
        }
        Command::CaptureInfraredStrip => {
            return acquisition::capture_infrared_strip(scanner).map(capture_reply);
        }
        Command::CaptureMounted => return acquisition::capture_mounted(scanner).map(capture_reply),
        Command::CaptureConfigured {
            mounted_slide,
            focus,
            settings,
        } => {
            return acquisition::capture_configured(scanner, mounted_slide, focus, settings)
                .map(capture_reply);
        }
    };
    Ok((reply, None))
}

#[cfg(feature = "device")]
fn nudge_reply(receipt: crate::film_nudge::NudgeReceipt) -> Reply {
    Reply::Motion {
        before: receipt.status_before,
        after: receipt.status_after,
        confirmed: true,
    }
}

#[cfg(feature = "device")]
fn motion_reply(receipt: crate::film_transport::TransportReceipt) -> Reply {
    Reply::Motion {
        before: receipt.status_before,
        after: receipt.status_after,
        confirmed: receipt.expected_index_reported(),
    }
}

#[cfg(feature = "device")]
fn capture_reply(capture: CurrentFrame) -> (Reply, Option<RawFrame>) {
    let info = Capture {
        width: capture.frame.width(),
        height: capture.frame.height(),
        dpi: capture.dpi,
        infrared_samples: capture.frame.infrared_samples().map(|ir| ir.len() as u32),
        shading: capture.shading.map(|calibration| Shading {
            targets: *calibration.targets(),
            columns: calibration.columns().to_vec(),
        }),
        focus: capture.focus,
    };
    (Reply::Capture(info), Some(capture.frame))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_image_is_loaded_and_distinct_from_the_ejected_strip() {
        for index in [4, 5] {
            for focus in [0, 1, 8, 30] {
                let current = [0, 0, index, focus, 30, 0, 0x35, 0];
                assert_eq!(settled_strip_index(&current), Some(index));
                assert!(possible_strip_end(&current));
                assert!(!is_empty_gate(&current));
                for flags in [0x05, 0x0d, 0x1d, 0x15, 0x24, 0x4d] {
                    let mut other = current;
                    other[6] = flags;
                    assert!(!possible_strip_end(&other));
                }
            }
        }
        let empty = [0, 0, 4, 3, 30, 0, 0x24, 0];
        assert!(is_empty_gate(&empty));
        assert!(!possible_strip_end(&empty));
        assert!(!is_loaded_strip(&empty));
        assert!(!is_empty_gate(&[0, 0, 5, 3, 30, 0, 0x24, 0]));
    }

    #[test]
    fn strip_classification_excludes_other_known_gates_and_unsettled_flags() {
        for raw in [
            MOUNTED_STATUS,
            MOUNTED_AFTER_SCAN_STATUS,
            EMPTY_STATUS,
            EMPTY_AFTER_SCAN_STATUS,
            STARTUP_STATUS,
            LEFT_EXIT_STATUS,
            [0, 0, 0, 1, 30, 0, 0x4d, 1],
        ] {
            assert!(!is_loaded_strip(&raw));
        }
        assert!(is_loaded_strip(&[0, 0, 1, 0, 30, 0, 0x0d, 1]));
    }

    #[test]
    fn special_strip_readings_require_the_exact_observed_profiles() {
        let readings = [
            [0, 0, 0, 0, 30, 0, 0x0d, 7],
            [0, 0, 0, 1, 30, 0, 0x0d, 7],
            [0, 0, 0, 0, 30, 0, 0x0d, 0x17],
            [0, 0, 0, 1, 30, 0, 0x0d, 0x17],
        ];
        for observed in readings {
            assert_eq!(settled_strip_index(&observed), Some(0));
            assert!(!is_mounted_slide(&observed));
            assert!(!is_empty_gate(&observed));
            for index in 0..observed.len() {
                for value in 0..=u8::MAX {
                    let mut other = observed;
                    other[index] = value;
                    // Replacing the final byte alone can restore a legacy profile.
                    let legacy = index == 7 && matches!(value, 0 | 1);
                    assert_eq!(
                        settled_strip_index(&other),
                        (legacy || readings.contains(&other)).then_some(0),
                        "{other:02x?}"
                    );
                }
            }
        }
    }

    #[test]
    fn strip_indices_require_a_settled_strip_even_at_boundaries() {
        for index in [0, 1, 127, 255] {
            assert_eq!(
                settled_strip_index(&[0, 0, index, 15, 30, 0, 0x1d, 1]),
                Some(index)
            );
        }
        for status in [
            STARTUP_STATUS,
            LEFT_EXIT_STATUS,
            EMPTY_STATUS,
            EMPTY_AFTER_SCAN_STATUS,
            MOUNTED_STATUS,
            MOUNTED_AFTER_SCAN_STATUS,
            [0, 0, 3, 0, 30, 0, 0x4d, 1],
            [0, 0, 3, 0, 30, 1, 0x0d, 1],
        ] {
            assert_eq!(settled_strip_index(&status), None);
        }
    }

    #[test]
    fn post_capture_busy_requires_the_exact_legacy_dd_error() {
        let wire = b"{\"result\":\"error\",\"message\":\"Command 0xdd returned status 0x08, expected 0x01\"}\n";
        assert!(is_post_capture_busy(&decode_reply(wire).unwrap_err()));
        for message in [
            "Command 0x1b returned status 0x08, expected 0x01",
            "Command 0xdd returned status 0x02, expected 0x01",
            "Command 0xdd returned status 0x08, expected 0x00",
            "Command 0xdd returned status 0x08, expected 0x01.",
            "Scanner: Command 0xdd returned status 0x08, expected 0x01",
            "Connection timed out",
        ] {
            assert!(!is_post_capture_busy(&io::Error::other(message)));
        }
    }

    #[test]
    fn slide_and_empty_classification_require_an_exact_observation() {
        for raw in [
            MOUNTED_STATUS,
            MOUNTED_AFTER_SCAN_STATUS,
            E3_MOUNTED_STATUS,
            E3_MOUNTED_AFTER_SCAN_STATUS,
        ] {
            assert!(is_mounted_slide(&raw));
            assert!(!is_empty_gate(&raw));
        }
        for raw in [EMPTY_STATUS, EMPTY_AFTER_SCAN_STATUS, E3_EMPTY_STATUS] {
            assert!(is_empty_gate(&raw));
            assert!(!is_mounted_slide(&raw));
        }
        for raw in [
            STARTUP_STATUS,
            LEFT_EXIT_STATUS,
            [0, 0, 1, 0, 30, 0, 0x0d, 1],
            [0, 0, 0, 1, 80, 0, 1, 1],
            [0, 0, 0, 2, 80, 0, 0, 1],
            [0, 0, 0xe3, 0, 0x50, 1, 1, 7],
            [0, 0, 0xe3, 3, 0x50, 0, 0, 7],
        ] {
            assert!(!is_mounted_slide(&raw));
            assert!(!is_empty_gate(&raw));
        }
    }

    #[test]
    fn only_observed_e3_17_gate_pairs_are_classified() {
        for present in [0, 1] {
            let raw = [0, 0, 0xe3, 0, 0x50, 0, present, 0x17];
            assert_eq!(is_mounted_slide(&raw), present == 1);
            assert_eq!(is_empty_gate(&raw), present == 0);
            assert_eq!(settled_strip_index(&raw), None);
            let after = [0, 0, 0xe3, 3, 0x50, 0, present, 0x17];
            assert_eq!(is_mounted_slide(&after), present == 1);
            assert!(!is_empty_gate(&after));
            assert_eq!(settled_strip_index(&after), None);
            for (byte, value) in [(3, 2), (5, 1), (6, 5), (7, 0x13)] {
                let mut unknown = raw;
                unknown[byte] = value;
                assert!(!is_mounted_slide(&unknown));
                assert!(!is_empty_gate(&unknown));
                assert_eq!(settled_strip_index(&unknown), None);
            }
        }
    }

    #[test]
    fn restart_warning_is_specific_to_the_observed_fault_flag() {
        for busy in [0, 1] {
            assert!(requires_restart(&[0, 0, 0, 1, 30, busy, 0x4d, 1]));
        }
        for status in [
            MOUNTED_STATUS,
            MOUNTED_AFTER_SCAN_STATUS,
            EMPTY_STATUS,
            EMPTY_AFTER_SCAN_STATUS,
            STARTUP_STATUS,
            LEFT_EXIT_STATUS,
            [0, 0, 0, 1, 30, 0, 0x0d, 1],
            [0, 0, 0, 1, 30, 0, 0x4c, 1],
        ] {
            assert!(!requires_restart(&status));
        }
    }

    #[test]
    fn unknown_parameters_are_rejected_during_protocol_decoding() {
        for operation in [
            Command::Identify,
            Command::Status,
            Command::CaptureMounted,
            Command::CaptureInfraredStrip,
            Command::Capture { focus: None },
            Command::CaptureConfigured {
                mounted_slide: true,
                focus: None,
                settings: Settings::default(),
            },
            Command::Focus { position: None },
            Command::Nudge {
                next: true,
                steps: 1,
            },
            Command::NudgeFrom {
                expected_index: 2,
                next: true,
                steps: 8,
            },
            Command::Move { next: true },
            Command::AdvanceFrom { expected_index: 1 },
        ] {
            let request = Request {
                protocol: PROTOCOL,
                location: "invalid",
                operation,
            };
            let mut data = serde_json::to_value(&request).unwrap();
            data["operation"]["light"] = serde_json::json!(4);
            let line = serde_json::to_vec(&data).unwrap();
            assert!(
                serde_json::from_slice::<Request>(&line).is_err(),
                "{operation:?}"
            );
        }
    }

    #[test]
    fn high_resolution_strip_profile_and_wire_are_independent_of_existing_controls() {
        let profile = high_resolution_strip_capabilities();
        assert_eq!(
            serde_json::to_value(profile).unwrap(),
            serde_json::json!({
                "profile_version":1,
                "settings":{"resolution_ppi":5000,"bits_per_channel":16,"channels":"rgb","relative_exposure_percent":100},
                "focus_positions":[1,8]
            })
        );
        for focus in [1, 8] {
            assert!(profile.settings.validate(false, Some(focus)).is_err());
            let operation = Command::CaptureHighResolutionStrip {
                expected_index: 0,
                focus,
            };
            let mut wire = serde_json::to_value(operation).unwrap();
            assert_eq!(
                wire,
                serde_json::json!({"command":"capture_high_resolution_strip","expected_index":0,"focus":focus})
            );
            for field in ["expected_index", "focus"] {
                let mut missing = wire.clone();
                missing.as_object_mut().unwrap().remove(field);
                assert!(serde_json::from_value::<Command>(missing).is_err());
            }
            wire["settings"] = serde_json::to_value(profile.settings).unwrap();
            assert!(serde_json::from_value::<Command>(wire).is_err());
        }
        let measured = [0, 0, 0, 0, 30, 0, 0x0d, 0x17];
        for i in 0..8 {
            for value in 0..=u8::MAX {
                let mut other = measured;
                other[i] = value;
                assert_eq!(
                    high_resolution_strip_index(&other),
                    (other == measured).then_some(0)
                );
            }
        }
        for f in 0..=u8::MAX {
            assert_eq!(
                validate_high_resolution_strip(0, f).is_ok(),
                matches!(f, 1 | 8)
            );
            assert_eq!(validate_high_resolution_strip(f, 1).is_ok(), f == 0);
        }
    }

    #[cfg(feature = "device")]
    #[test]
    fn high_resolution_strip_refuses_invalid_requests_before_usb() {
        for (expected_index, focus) in [(0, 0), (0, 2), (0, 9), (0, 30), (1, 8), (5, 1)] {
            let request = Request {
                protocol: PROTOCOL,
                location: "invalid",
                operation: Command::CaptureHighResolutionStrip {
                    expected_index,
                    focus,
                },
            };
            let err = handle(request).err().unwrap();
            assert_eq!(err.kind(), io::ErrorKind::Unsupported);
            assert!(err.to_string().contains("5000 ppi"));
        }
    }

    #[test]
    fn high_resolution_strip_reply_requires_focus_and_exact_postcheck() {
        for focus in [1, 8] {
            let before = FocusStatus {
                current: focus,
                minimum: 1,
                maximum: 30,
                relative_index: 0,
            };
            let after = FocusStatus {
                current: 0,
                ..before
            };
            let valid = FocusVerification {
                requested: focus,
                before_scan: before,
                after_scan: Ok(after),
                release_warning: None,
            };
            assert!(verify_high_resolution_focus(0, focus, Some(&valid)).is_ok());
            let header = |reading| Capture {
                width: 7101,
                height: 4784,
                dpi: 5000,
                focus: reading,
                infrared_samples: None,
                shading: Some(Shading {
                    targets: [1.; 3],
                    columns: vec![[1.; 3]; 7101],
                }),
            };
            assert!(
                header(Some(valid.clone()))
                    .decode(&[])
                    .err()
                    .unwrap()
                    .to_string()
                    .contains("mounted slide")
            );
            for bad in [
                None,
                Some(FocusVerification {
                    requested: 9,
                    ..valid.clone()
                }),
                Some(FocusVerification {
                    before_scan: after,
                    ..valid.clone()
                }),
                Some(FocusVerification {
                    after_scan: Ok(before),
                    ..valid.clone()
                }),
                Some(FocusVerification {
                    after_scan: Ok(FocusStatus {
                        relative_index: 1,
                        ..after
                    }),
                    ..valid.clone()
                }),
                Some(FocusVerification {
                    after_scan: Err("failed".into()),
                    ..valid.clone()
                }),
                Some(FocusVerification {
                    release_warning: Some("failed".into()),
                    ..valid.clone()
                }),
            ] {
                assert!(
                    header(bad)
                        .decode_high_resolution_strip(&[], 0, focus)
                        .err()
                        .unwrap()
                        .to_string()
                        .contains("readback")
                );
            }
            for omit in [true, false] {
                let mut c = header(Some(valid.clone()));
                if omit {
                    c.shading = None;
                } else {
                    c.infrared_samples = Some(7101 * 4784);
                }
                assert!(
                    c.decode_high_resolution_strip(&[], 0, focus)
                        .err()
                        .unwrap()
                        .to_string()
                        .contains("calibrated")
                );
            }
            assert!(
                header(Some(valid))
                    .decode_high_resolution_strip(&[0; 2], 0, focus)
                    .is_err()
            );
        }
    }

    #[test]
    fn guarded_nudge_requires_explicit_index_direction_and_count() {
        let wire =
            serde_json::json!({"command":"nudge_from","expected_index":2,"next":true,"steps":8});
        assert_eq!(
            serde_json::to_value(Command::NudgeFrom {
                expected_index: 2,
                next: true,
                steps: 8
            })
            .unwrap(),
            wire
        );
        assert!(matches!(
            serde_json::from_value::<Command>(wire.clone()).unwrap(),
            Command::NudgeFrom {
                expected_index: 2,
                next: true,
                steps: 8
            }
        ));
        for field in ["expected_index", "next", "steps"] {
            let mut missing = wire.clone();
            missing.as_object_mut().unwrap().remove(field);
            assert!(serde_json::from_value::<Command>(missing).is_err());
            let mut invalid = wire.clone();
            invalid[field] = serde_json::json!(256);
            assert!(serde_json::from_value::<Command>(invalid).is_err());
        }
    }

    #[cfg(feature = "device")]
    #[test]
    fn guarded_nudge_rejects_zero_before_opening_a_device() {
        let request = Request {
            protocol: PROTOCOL,
            location: "invalid",
            operation: Command::NudgeFrom {
                expected_index: 2,
                next: true,
                steps: 0,
            },
        };
        let error = handle(request).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(error.to_string().contains("fine-positioning count"));
    }

    #[test]
    fn guarded_advance_requires_one_explicit_index_and_no_direction_override() {
        let wire = serde_json::json!({"command":"advance_from","expected_index":3});
        assert_eq!(
            serde_json::to_value(Command::AdvanceFrom { expected_index: 3 }).unwrap(),
            wire
        );
        assert!(matches!(
            serde_json::from_value::<Command>(wire).unwrap(),
            Command::AdvanceFrom { expected_index: 3 }
        ));
        for invalid in [
            serde_json::json!({"command":"advance_from"}),
            serde_json::json!({"command":"advance_from","expected_index":256}),
            serde_json::json!({"command":"advance_from","expected_index":0,"next":false}),
        ] {
            assert!(serde_json::from_value::<Command>(invalid).is_err());
        }
    }

    #[test]
    fn configured_capture_has_a_distinct_protocol_one_command() {
        let command = Command::CaptureConfigured {
            mounted_slide: false,
            focus: Some(12),
            settings: Settings::default(),
        };
        let data = serde_json::to_value(command).unwrap();
        assert_eq!(
            data,
            serde_json::json!({
                "command": "capture_configured", "mounted_slide": false,
                "focus": 12, "settings": Settings::default()
            })
        );
        assert!(matches!(serde_json::from_value::<Command>(data).unwrap(),
            Command::CaptureConfigured { mounted_slide: false, focus: Some(12), settings }
            if settings == Settings::default()));
    }

    #[cfg(feature = "device")]
    #[test]
    fn invalid_configured_commands_fail_before_usb_location_selection() {
        let settings = Settings::default();
        for (mounted_slide, focus, supplied) in [
            (true, Some(1), settings),
            (false, Some(31), settings),
            (
                false,
                None,
                Settings {
                    resolution_ppi: 2500,
                    ..settings
                },
            ),
            (
                true,
                None,
                Settings {
                    resolution_ppi: 2500,
                    relative_exposure_percent: 125,
                    ..settings
                },
            ),
            (
                false,
                None,
                Settings {
                    relative_exposure_percent: 125,
                    ..settings
                },
            ),
            (
                true,
                None,
                Settings {
                    relative_exposure_percent: 124,
                    ..settings
                },
            ),
            (
                true,
                Some(1),
                Settings {
                    relative_exposure_percent: 125,
                    ..settings
                },
            ),
            (
                false,
                None,
                Settings {
                    resolution_ppi: 2400,
                    ..settings
                },
            ),
        ] {
            let request = Request {
                protocol: PROTOCOL,
                location: "invalid",
                operation: Command::CaptureConfigured {
                    mounted_slide,
                    focus,
                    settings: supplied,
                },
            };
            let mut line = serde_json::to_vec(&request).unwrap();
            line.push(b'\n');
            let mut output = Vec::new();
            run(line.as_slice(), &mut output).unwrap();
            assert_eq!(
                decode_reply(&output).unwrap_err().to_string(),
                supplied
                    .validate(mounted_slide, focus)
                    .unwrap_err()
                    .to_string()
            );
        }
    }

    #[test]
    fn mounted_capture_is_an_explicit_operation_without_a_focus_setting() {
        let wire = r#"{"command":"capture_mounted"}"#;
        assert_eq!(
            serde_json::to_string(&Command::CaptureMounted).unwrap(),
            wire
        );
        assert!(matches!(
            serde_json::from_str::<Command>(wire).unwrap(),
            Command::CaptureMounted
        ));
        assert_eq!(MOUNTED_STATUS, [0, 0, 0, 0, 80, 0, 1, 1]);
        assert_eq!(MOUNTED_AFTER_SCAN_STATUS, [0, 0, 0, 3, 80, 0, 1, 1]);
        assert_eq!(EMPTY_STATUS, [0, 0, 0, 0, 80, 0, 0, 1]);
        assert_eq!(EMPTY_AFTER_SCAN_STATUS, [0, 0, 0, 3, 80, 0, 0, 1]);
    }

    #[test]
    fn host_can_encode_a_capture_request_and_decode_a_focus_reply() {
        let request = Request {
            protocol: PROTOCOL,
            location: "bus:1",
            operation: Command::Capture { focus: Some(12) },
        };
        assert_eq!(
            serde_json::to_value(request).unwrap(),
            serde_json::json!({
                "protocol": 1,
                "location": "bus:1",
                "operation": {"command":"capture", "focus":12}
            })
        );
        let data = br#"{"result":"focus","reading":{"current":12,"minimum":1,"maximum":30,"relative_index":2}}
"#;
        let (reply, plane) = decode_reply(data).unwrap();
        assert!(plane.is_empty());
        assert!(matches!(
            reply,
            Reply::Focus {
                reading: FocusStatus {
                    current: 12,
                    relative_index: 2,
                    ..
                }
            }
        ));
    }

    #[cfg(feature = "device")]
    #[test]
    fn mismatched_protocol_is_rejected_before_usb() {
        let input = br#"{"protocol":99,"location":"bus:1","operation":{"command":"identify"}}"#;
        let mut input = input.to_vec();
        input.push(b'\n');
        let mut output = Vec::new();
        run(input.as_slice(), &mut output).unwrap();
        assert!(
            decode_reply(&output)
                .unwrap_err()
                .to_string()
                .contains("protocol version")
        );
    }

    #[test]
    fn mounted_worker_header_matches_resolution_and_calibration_width() {
        for (dpi, width, height, calibrated) in [
            (5000, 7101, 4784, false),
            (5000, 7100, 4784, true),
            (5000, 7101, 4783, true),
            (2500, 7101, 4784, true),
            (5000, 3550, 2392, true),
            (2500, 3550, 2392, false),
            (2500, 3550, 2391, true),
            (1250, 3550, 2392, true),
            (2500, 1775, 1196, true),
        ] {
            let capture = Capture {
                infrared_samples: None,
                dpi,
                width,
                height,
                focus: None,
                shading: calibrated.then(|| Shading {
                    targets: [1.; 3],
                    columns: vec![[1.; 3]; width as usize],
                }),
            };
            let err = capture.decode(&[]).err().unwrap();
            assert!(
                err.to_string()
                    .contains(if calibrated { "geometry" } else { "calibrated" })
            );
        }
    }

    #[test]
    fn mounted_5000_ppi_requires_every_calibration_column_and_sample() {
        for columns in [7100, 7101, 7102] {
            let reply = Reply::Capture(Capture {
                infrared_samples: None,
                dpi: 5000,
                width: 7101,
                height: 4784,
                focus: None,
                shading: Some(Shading {
                    targets: [1.; 3],
                    columns: vec![[1.; 3]; columns],
                }),
            });
            let mut header = serde_json::to_vec(&reply).unwrap();
            header.push(b'\n');
            let (Reply::Capture(capture), plane) = decode_reply(&header).unwrap() else {
                panic!("Unexpected reply")
            };
            let error = capture.decode(plane).err().unwrap();
            assert_eq!(
                error.to_string().contains("number of calibration columns"),
                columns != 7101
            );
        }
    }

    #[test]
    fn scan_reply_requires_the_measured_geometry_and_complete_samples() {
        let capture = Capture {
            infrared_samples: None,
            width: 1775,
            height: 1196,
            dpi: 1250,
            shading: None,
            focus: None,
        };
        assert!(capture.decode(&[1, 0, 3, 0, 5, 0]).is_err());
    }
    #[cfg(feature = "device")]
    #[test]
    fn infrared_is_opt_in_and_the_rgb_header_is_unchanged() {
        let reading = FocusStatus {
            current: 1,
            minimum: 1,
            maximum: 30,
            relative_index: 2,
        };
        for infrared in [false, true] {
            let mut frame = RawFrame::new(1775, 1196, vec![0x4321; 6368700]).unwrap();
            if infrared {
                frame = frame.with_infrared(vec![0xabcd; 2122900]).unwrap();
            }
            let (reply, frame) = capture_reply(CurrentFrame {
                frame,
                dpi: 1250,
                shading: None,
                focus: Some(FocusVerification {
                    requested: 1,
                    before_scan: reading,
                    after_scan: Ok(reading),
                    release_warning: None,
                }),
            });
            let header = serde_json::to_value(&reply).unwrap();
            assert_eq!(header.get("infrared_samples").is_some(), infrared);
            let mut bytes = Vec::new();
            write_reply(&mut bytes, reply, frame).unwrap();
            let (Reply::Capture(capture), plane) = decode_reply(&bytes).unwrap() else {
                panic!()
            };
            assert_eq!(plane.len(), if infrared { 16983200 } else { 12737400 });
            let data = capture.decode(plane).unwrap();
            assert!(data.frame.samples().iter().all(|&sample| sample == 0x4321));
            assert_eq!(data.frame.infrared_samples().is_some(), infrared);
            if let Some(ir) = data.frame.infrared_samples() {
                assert!(ir.iter().all(|&sample| sample == 0xabcd));
                let (Reply::Capture(capture), plane) = decode_reply(&bytes).unwrap() else {
                    panic!()
                };
                assert!(capture.decode(&plane[..plane.len() - 2]).is_err());
            }
        }
        let cmd: Command = serde_json::from_str(r#"{"command":"capture_infrared_strip"}"#).unwrap();
        assert!(matches!(cmd, Command::CaptureInfraredStrip));
    }
}
