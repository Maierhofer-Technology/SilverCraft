//! Versioned JSON header and optional packed RGB16LE plane for the driver process.
use crate::{
    acquisition::{self, CurrentFrame},
    calibration::ShadingCalibration,
    film_transport::FilmDirection,
    focus::{FocusStatus, FocusVerification},
    transport::Scanner,
};
use scanner_interface::RawFrame;
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, Write};

pub const PROTOCOL: u32 = 1;
const MAX_REQUEST: u64 = 4096;
const MAX_HEADER: usize = 1 << 20;
const BENCH_WIDTH: u32 = 1775;
const BENCH_HEIGHT: u32 = 1196;

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum Command {
    Identify,
    Status,
    Capture { focus: Option<u8> },
    Focus { position: Option<u8> },
    Move { next: bool },
    Nudge { next: bool, steps: u8 },
}

#[derive(Debug, Deserialize, Serialize)]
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
}

#[derive(Debug, Deserialize, Serialize)]
struct Shading {
    targets: [f64; 3],
    columns: Vec<[f64; 3]>,
}

impl Capture {
    pub fn decode(self, plane: &[u8]) -> io::Result<CurrentFrame> {
        if (self.width, self.height, self.dpi) != (BENCH_WIDTH, BENCH_HEIGHT, 1250) {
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
        Ok(CurrentFrame {
            frame: RawFrame::from_le_rgb16(self.width, self.height, plane)?,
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
    serde_json::to_writer(&mut output, &reply).map_err(io::Error::other)?;
    output.write_all(b"\n")?;
    if let Some(frame) = frame {
        for chunk in frame.samples().chunks(4096) {
            let bytes: Vec<_> = chunk
                .iter()
                .flat_map(|sample| sample.to_le_bytes())
                .collect();
            output.write_all(&bytes)?;
        }
    }
    output.flush()
}

fn direction(next: bool) -> FilmDirection {
    if next {
        FilmDirection::Next
    } else {
        FilmDirection::Previous
    }
}

fn handle(request: Request<'_>) -> io::Result<(Reply, Option<RawFrame>)> {
    if request.protocol != PROTOCOL {
        return Err(io::Error::other(
            "Unsupported scanner worker protocol version.",
        ));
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
        Command::Move { next } => {
            let move_result = scanner
                .move_film(direction(next))
                .map_err(io::Error::other)?;
            Reply::Motion {
                before: move_result.status_before,
                after: move_result.status_after,
                confirmed: move_result.expected_index_reported(),
            }
        }
        Command::Nudge { next, steps } => {
            let move_result = scanner
                .nudge_film_steps(direction(next), steps)
                .map_err(io::Error::other)?;
            Reply::Motion {
                before: move_result.status_before,
                after: move_result.status_after,
                confirmed: true,
            }
        }
        Command::Capture { focus } => {
            let capture = acquisition::capture_current_frame_with_focus(scanner, focus)?;
            let info = Capture {
                width: capture.frame.width(),
                height: capture.frame.height(),
                dpi: capture.dpi,
                shading: capture.shading.map(|calibration| Shading {
                    targets: *calibration.targets(),
                    columns: calibration.columns().to_vec(),
                }),
                focus: capture.focus,
            };
            return Ok((Reply::Capture(info), Some(capture.frame)));
        }
    };
    Ok((reply, None))
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn scan_reply_requires_the_measured_geometry_and_complete_samples() {
        let capture = Capture {
            width: BENCH_WIDTH,
            height: BENCH_HEIGHT,
            dpi: 1250,
            shading: None,
            focus: None,
        };
        assert!(capture.decode(&[1, 0, 3, 0, 5, 0]).is_err());
    }
}
