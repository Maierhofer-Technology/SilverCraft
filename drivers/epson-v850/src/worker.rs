//! Protocol 1. One JSON request line, one JSON reply line, then RGB16LE for a capture.
use crate::controls::Settings;
use serde::{Deserialize, Serialize};
use std::io;

const MAX_LINE: usize = 4096;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Identify,
    Capture { resolution_ppi: u32 },
    CaptureConfigured { settings: Settings },
    CaptureHolderOverview { resolution_ppi: u32 },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request<'a> {
    pub protocol: u32,
    pub location: &'a str,
    pub operation: Command,
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "result", rename_all = "snake_case", deny_unknown_fields)]
pub enum Reply {
    Identity {
        firmware: String,
    },
    Capture {
        width: u32,
        height: u32,
        resolution_ppi: u32,
    },
    Error {
        message: String,
    },
}

/// Parse only the bounded header and borrow the packed raster in place. The
/// host must compare the header with its requested resolution and geometry.
pub fn decode_reply(bytes: &[u8]) -> io::Result<(Reply, &[u8])> {
    let end = bytes
        .iter()
        .take(MAX_LINE)
        .position(|&b| b == b'\n')
        .ok_or_else(|| io::Error::other("Missing or oversized Epson driver reply header."))?;
    let reply: Reply = serde_json::from_slice(&bytes[..end]).map_err(io::Error::other)?;
    let plane = &bytes[end + 1..];
    match reply {
        Reply::Capture { width, height, .. } => {
            let count = (width as usize)
                .checked_mul(height as usize)
                .and_then(|n| n.checked_mul(6));
            if plane.is_empty() || count != Some(plane.len()) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Incorrect Epson RGB16 payload length.",
                ));
            }
        }
        _ if !plane.is_empty() => return Err(io::Error::other("Unexpected Epson driver payload.")),
        Reply::Error { message } => return Err(io::Error::other(message)),
        Reply::Identity { .. } => {}
    }
    Ok((reply, plane))
}

#[cfg(feature = "device")]
pub use device::run;

#[cfg(feature = "device")]
mod device {
    use super::*;
    use crate::{
        WORKER_PROTOCOL, capture_configured_at, capture_holder_at, capture_holder_overview_at,
        identify_at,
    };
    use scanner_interface::RawFrame;
    use std::io::{BufRead, Write};

    fn handle(bytes: &[u8]) -> io::Result<(Reply, Option<RawFrame>)> {
        if !bytes.ends_with(b"\n") {
            return Err(io::Error::other(
                "Missing or oversized Epson driver request.",
            ));
        }
        let request: Request<'_> = serde_json::from_slice(bytes)
            .map_err(|_| io::Error::other("Invalid Epson driver request."))?;
        if request.protocol != WORKER_PROTOCOL {
            return Err(io::Error::other(
                "Unsupported Epson driver protocol version.",
            ));
        }
        let (resolution_ppi, frame) = match request.operation {
            Command::Identify => {
                return Ok((
                    Reply::Identity {
                        firmware: identify_at(request.location)?,
                    },
                    None,
                ));
            }
            Command::Capture { resolution_ppi } => (
                resolution_ppi,
                capture_holder_at(request.location, resolution_ppi)?,
            ),
            Command::CaptureConfigured { settings } => (
                settings.resolution_ppi,
                capture_configured_at(request.location, settings)?,
            ),
            Command::CaptureHolderOverview { resolution_ppi } => (
                resolution_ppi,
                capture_holder_overview_at(request.location, resolution_ppi)?,
            ),
        };
        Ok((
            Reply::Capture {
                width: frame.width(),
                height: frame.height(),
                resolution_ppi,
            },
            Some(frame),
        ))
    }

    fn send(mut output: impl Write, reply: &Reply, frame: Option<&RawFrame>) -> io::Result<()> {
        serde_json::to_writer(&mut output, reply).map_err(io::Error::other)?;
        output.write_all(b"\n")?;
        if let Some(frame) = frame {
            // A 2400 ppi holder frame exceeds 300 MiB. Never allocate a second raster.
            let mut buffer = [0_u8; 32 * 1024];
            for chunk in frame.samples().chunks(buffer.len() / 2) {
                for (bytes, sample) in buffer.as_chunks_mut::<2>().0.iter_mut().zip(chunk) {
                    *bytes = sample.to_le_bytes();
                }
                output.write_all(&buffer[..chunk.len() * 2])?;
            }
        }
        output.flush()
    }

    /// Handle one request. A failed operation emits only a structured error.
    pub fn run(input: impl BufRead, output: impl Write) -> io::Result<()> {
        let mut line = Vec::new();
        input.take(MAX_LINE as u64).read_until(b'\n', &mut line)?;
        match handle(&line) {
            Ok((reply, frame)) => send(output, &reply, frame.as_ref()),
            Err(error) => send(
                output,
                &Reply::Error {
                    message: error.to_string(),
                },
                None,
            ),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn reject_invalid_requests_before_device_access() {
            for input in [
                "",
                "{}",
                "{}\n",
                "{\"protocol\":2,\"location\":\"test:1\",\"operation\":{\"command\":\"identify\"}}\n",
                "{\"protocol\":1,\"location\":\"test:1\",\"operation\":{\"command\":\"capture\",\"resolution_ppi\":601}}\n",
                "{\"protocol\":1,\"location\":\"\",\"operation\":{\"command\":\"identify\"}}\n",
                &format!("{}\n", " ".repeat(MAX_LINE)),
            ] {
                let mut out = Vec::new();
                run(input.as_bytes(), &mut out).unwrap();
                assert!(matches!(
                    serde_json::from_slice::<Reply>(&out).unwrap(),
                    Reply::Error { .. }
                ));
                assert!(decode_reply(&out).is_err());
            }
        }

        #[test]
        fn reject_unknown_controls_and_formats_before_location_validation() {
            let request = Request {
                protocol: WORKER_PROTOCOL,
                location: "invalid",
                operation: Command::CaptureConfigured {
                    settings: Settings::default(),
                },
            };
            for (field, value, message) in [
                ("gain", 1, "Invalid Epson driver request"),
                ("gamma_selector", 2, "Invalid Epson driver request"),
                ("bits_per_channel", 8, "Only interleaved Epson RGB16"),
                ("resolution_ppi", 601, "No verified Epson holder profile"),
            ] {
                let mut payload = serde_json::to_value(&request).unwrap();
                payload["operation"]["settings"][field] = value.into();
                let input = format!("{payload}\n");
                let mut output = Vec::new();
                run(input.as_bytes(), &mut output).unwrap();
                assert!(
                    decode_reply(&output)
                        .unwrap_err()
                        .to_string()
                        .contains(message)
                );
            }
        }

        #[test]
        fn overview_rejects_unverified_resolution_and_caller_geometry_before_usb() {
            for (operation, message) in [
                (
                    serde_json::json!({"command":"capture_holder_overview","resolution_ppi":600}),
                    "No verified Epson holder overview",
                ),
                (
                    serde_json::json!({"command":"capture_holder_overview","resolution_ppi":150,"x":1}),
                    "Invalid Epson driver request",
                ),
                (
                    serde_json::json!({"command":"capture_holder_overview","resolution_ppi":150,"source":"reflective"}),
                    "Invalid Epson driver request",
                ),
            ] {
                let payload =
                    serde_json::json!({"protocol":1,"location":"invalid","operation":operation});
                let mut output = Vec::new();
                run(format!("{payload}\n").as_bytes(), &mut output).unwrap();
                assert!(
                    decode_reply(&output)
                        .unwrap_err()
                        .to_string()
                        .contains(message)
                );
            }
        }

        #[test]
        fn reject_holder_only_resolution_on_glass_before_location_validation() {
            let input = br#"{"protocol":1,"location":"invalid","operation":{"command":"capture_configured","settings":{"source":"reflective","channels":"interleaved_rgb","bits_per_channel":16,"resolution_ppi":600}}}
"#;
            let mut out = Vec::new();
            run(input.as_slice(), &mut out).unwrap();
            assert!(
                decode_reply(&out)
                    .unwrap_err()
                    .to_string()
                    .contains("300 ppi Epson print")
            );
        }

        #[test]
        fn capture_stream_preserves_rgb_order_little_endian_and_partial_chunks() {
            let samples = [0x1234, 0xab0a, 0xffff].repeat(6001);
            let frame = RawFrame::new(6001, 1, samples).unwrap();
            let reply = Reply::Capture {
                width: 6001,
                height: 1,
                resolution_ppi: 2400,
            };
            let mut out = Vec::new();
            send(&mut out, &reply, Some(&frame)).unwrap();
            let (header, bytes) = decode_reply(&out).unwrap();
            assert_eq!(header, reply);
            assert_eq!(bytes, [0x34, 0x12, 0x0a, 0xab, 0xff, 0xff].repeat(6001));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_request_has_only_the_measured_controls() {
        let request = Request {
            protocol: crate::WORKER_PROTOCOL,
            location: "test:1",
            operation: Command::CaptureConfigured {
                settings: Settings::default(),
            },
        };
        let bytes = serde_json::to_vec(&request).unwrap();
        let decoded: Request<'_> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(decoded.operation, request.operation);
        assert_eq!(
            serde_json::to_value(request.operation).unwrap(),
            serde_json::json!({
                "command": "capture_configured",
                "settings": {
                    "source": "dry_holder", "channels": "interleaved_rgb",
                    "bits_per_channel": 16, "resolution_ppi": 300
                }
            })
        );
    }

    #[test]
    fn host_can_exchange_protocol_one_requests_and_replies() {
        let payload = serde_json::to_string(&Request {
            protocol: crate::WORKER_PROTOCOL,
            location: "test:1",
            operation: Command::Capture {
                resolution_ppi: 2400,
            },
        })
        .unwrap();
        assert_eq!(
            payload,
            r#"{"protocol":1,"location":"test:1","operation":{"command":"capture","resolution_ppi":2400}}"#
        );
        let (reply, plane) =
            decode_reply(b"{\"result\":\"identity\",\"firmware\":\"1.11\"}\n").unwrap();
        assert_eq!(
            reply,
            Reply::Identity {
                firmware: "1.11".into()
            }
        );
        assert!(plane.is_empty());
        let error =
            decode_reply(b"{\"result\":\"error\",\"message\":\"Not ready.\"}\n").unwrap_err();
        assert_eq!(error.to_string(), "Not ready.");
    }

    #[test]
    fn host_rejects_malformed_headers_incomplete_planes_and_extra_bytes() {
        let capture = b"{\"result\":\"capture\",\"width\":1,\"height\":1,\"resolution_ppi\":150}\n";
        for n in [0, 5, 6, 7] {
            let mut bytes = capture.to_vec();
            bytes.extend_from_slice(&[0; 7][..n]);
            assert_eq!(decode_reply(&bytes).is_ok(), n == 6);
        }
        assert!(decode_reply(b"{\"result\":\"identity\",\"firmware\":\"1.11\"}\nx").is_err());
        assert!(decode_reply(b"{\"result\":\"identity\",\"firmware\":\"1.11\"}").is_err());
        assert!(decode_reply(&[b' '; MAX_LINE + 1]).is_err());
        assert!(decode_reply(b"{\"result\":\"capture\",\"width\":4294967295,\"height\":4294967295,\"resolution_ppi\":150}\n0").is_err());
    }
}
