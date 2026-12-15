//! One bounded request to an installed scanner worker. Never replay a command.
use reflecta_rps10m::worker::{Command as Operation, Request};
use std::{
    io::{self, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

// Each capture operation bounds the packed planes independently of its JSON header.
const HEADER_BYTES: u64 = 1 << 20;
const CAPTURE_BYTES: u64 = 1_775 * 1_196 * 6;

pub(super) fn controls(executable: &Path) -> io::Result<Vec<u8>> {
    profile(executable, "--capture-controls")
}

pub(super) fn infrared_controls(executable: &Path) -> io::Result<Vec<u8>> {
    profile(executable, "--infrared-controls")
}

pub(super) fn overview_controls(executable: &Path) -> io::Result<Vec<u8>> {
    profile(executable, "--holder-overview-controls")
}

pub(super) fn high_resolution_strip_controls(executable: &Path) -> io::Result<Vec<u8>> {
    profile(executable, "--high-resolution-strip-controls")
}

fn profile(executable: &Path, flag: &str) -> io::Result<Vec<u8>> {
    run(
        Command::new(executable).arg(flag),
        Vec::new(),
        Duration::from_secs(5),
        65536,
    )
}

fn epson_limits(settings: epson_v850::controls::Settings) -> io::Result<(u64, u64)> {
    Ok(profile_limits(settings.profile()?))
}

fn profile_limits(profile: epson_v850::controls::Profile) -> (u64, u64) {
    let area = profile.geometry;
    // Allow time for initialization, readback and the pipe in addition to scanning.
    (
        profile.field.scan_timeout_secs() + 90,
        u64::from(area.width) * u64::from(area.height) * 6,
    )
}

pub(super) fn exchange_epson(
    executable: &Path,
    request: &epson_v850::worker::Request<'_>,
) -> io::Result<Vec<u8>> {
    use epson_v850::worker::Command as EpsonCommand;
    let mut input = serde_json::to_vec(request).map_err(io::Error::other)?;
    input.push(b'\n');
    let (timeout, bytes) = match request.operation {
        EpsonCommand::Identify => (15, 0),
        EpsonCommand::Capture { resolution_ppi } => epson_limits(epson_v850::controls::Settings {
            resolution_ppi,
            ..Default::default()
        })?,
        EpsonCommand::CaptureConfigured { settings } => epson_limits(settings)?,
        EpsonCommand::CaptureHolderOverview { resolution_ppi } => profile_limits(
            epson_v850::controls::holder_overview_profiles()
                .into_iter()
                .find(|p| p.resolution_ppi == resolution_ppi)
                .ok_or_else(super::unsupported_scanner_operation)?,
        ),
    };
    run(
        &mut Command::new(executable),
        input,
        Duration::from_secs(timeout),
        4096 + bytes,
    )
}

pub(super) fn exchange(executable: &Path, request: &Request<'_>) -> io::Result<Vec<u8>> {
    let mut input = serde_json::to_vec(request).map_err(io::Error::other)?;
    input.push(b'\n');
    let (timeout, limit) = match request.operation {
        Operation::CaptureHighResolutionStrip {
            expected_index,
            focus,
        } => {
            reflecta_rps10m::worker::validate_high_resolution_strip(expected_index, focus)?;
            (360, HEADER_BYTES + 7101 * 4784 * 6)
        }
        Operation::CaptureInfraredStrip => (240, HEADER_BYTES + 1775 * 1196 * 8),
        Operation::Capture { .. } | Operation::CaptureMounted => {
            (240, HEADER_BYTES + CAPTURE_BYTES)
        }
        Operation::CaptureConfigured {
            settings,
            mounted_slide,
            focus,
        } => {
            settings.validate(mounted_slide, focus)?;
            let (width, height) = reflecta_rps10m::controls::geometry(settings.resolution_ppi)?;
            (360, HEADER_BYTES + u64::from(width) * u64::from(height) * 6)
        }
        Operation::Identify => (15, HEADER_BYTES),
        // Standalone status waits for the optics to settle before the one DD read.
        Operation::Status => (30, HEADER_BYTES),
        _ => (60, HEADER_BYTES),
    };
    run(
        &mut Command::new(executable),
        input,
        Duration::from_secs(timeout),
        limit,
    )
    .map_err(|error| {
        let advice = match request.operation {
            Operation::Move { .. }
            | Operation::AdvanceFrom { .. }
            | Operation::Nudge { .. }
            | Operation::NudgeFrom { .. } => {
                "SilverCraft did not retry the movement. Check the film position before continuing."
            }
            Operation::Focus { position: Some(_) } => "Read the focus before setting it again.",
            _ => "Check the scanner connection and wait for it to be idle.",
        };
        io::Error::new(error.kind(), format!("{error} {advice}"))
    })
}

fn run(
    command: &mut Command,
    input: Vec<u8>,
    timeout: Duration,
    limit: u64,
) -> io::Result<Vec<u8>> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let result = communicate(&mut child, input, Instant::now() + timeout, limit);
    if result.is_err() {
        // Reap the worker before the caller drops the per-device claim. A worker
        // may already have exited between a pipe failure and the kill request.
        if let Err(error) = child.kill()
            && child.try_wait()?.is_none()
        {
            return Err(io::Error::new(
                error.kind(),
                format!("Could not stop the scanner driver. {error}"),
            ));
        }
        child.wait()?;
    }
    result
}

fn communicate(
    child: &mut Child,
    input: Vec<u8>,
    deadline: Instant,
    limit: u64,
) -> io::Result<Vec<u8>> {
    let mut stdin = child.stdin.take().expect("piped driver request");
    let stdout = child.stdout.take().expect("piped driver reply");
    let (send, receive) = mpsc::channel();
    // Drain stdout while the worker is running. A single capture exceeds
    // the pipe capacity, and either end of the pipe can stall.
    thread::Builder::new().spawn(move || {
        let sent = stdin.write_all(&input);
        drop(stdin);
        let _ = send.send(sent.and_then(|()| read_reply(stdout, limit)));
    })?;
    let timed_out = || io::Error::new(io::ErrorKind::TimedOut, "The scanner driver timed out.");
    let reply = receive
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|error| match error {
            RecvTimeoutError::Timeout => timed_out(),
            RecvTimeoutError::Disconnected => {
                io::Error::other("The scanner driver pipe closed unexpectedly.")
            }
        })??;

    // EOF can arrive before the process releases its USB interface.
    loop {
        if let Some(status) = child.try_wait()? {
            if status.success() {
                return Ok(reply);
            }
            return Err(io::Error::other(format!(
                "The scanner driver stopped with {status}."
            )));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(timed_out());
        }
        thread::sleep(remaining.min(Duration::from_millis(10)));
    }
}

fn read_reply(output: impl Read, limit: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    output.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The scanner driver reply exceeded its size limit.",
        ));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reply_limit_accepts_exact_size_and_stops_an_unbounded_stream() {
        assert_eq!(read_reply(&b"abc"[..], 3).unwrap(), b"abc");
        assert_eq!(
            read_reply(io::repeat(0), 3).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[cfg(unix)]
    fn simulate(script: &str, timeout: Duration, limit: u64) -> io::Result<Vec<u8>> {
        run(
            Command::new("/bin/sh").args(["-c", script]),
            b"request\n".to_vec(),
            timeout,
            limit,
        )
    }

    #[cfg(unix)]
    #[test]
    fn timeout_covers_stalled_read_and_stall_after_eof() {
        for script in ["exec sleep 30", "exec >&-; exec sleep 30"] {
            let error = simulate(script, Duration::from_millis(150), HEADER_BYTES).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        }
        let output = simulate("exec cat", Duration::from_secs(5), 8).unwrap();
        assert_eq!(output, b"request\n");
    }

    #[cfg(unix)]
    #[test]
    fn oversized_or_failed_process_cannot_publish_partial_output() {
        let timeout = Duration::from_secs(5);
        let error =
            simulate("read -r line; printf 'extra'; exec sleep 30", timeout, 4).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        let error = simulate("read -r line; printf 'ok'; exit 3", timeout, 4).unwrap_err();
        assert!(error.to_string().contains("stopped"));
    }
}
