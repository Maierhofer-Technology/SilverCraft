use super::naming::CapturePath;
use std::{
    io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU8, Ordering},
    thread,
    time::{Duration, Instant},
};

pub(super) const MIN_FRAMES: u8 = 2;
pub(super) const MAX_FRAMES: u8 = 40;
const STATUS_WAIT: Duration = Duration::from_secs(8);
const STATUS_POLL_INTERVAL: Duration = Duration::from_millis(250);
// Packaged reflecta worker protocol 1 returns the observed post-capture status as text.
const REFLECTA_POST_CAPTURE_STATUS: &str = "Command 0xdd returned status 0x08, expected 0x01";

pub(super) struct Plan {
    frames: Vec<(CapturePath, u32)>,
}

pub(super) struct Control {
    pub total: u8,
    completed: AtomicU8,
    stop: AtomicBool,
}

#[derive(Debug)]
pub(super) enum Stop {
    Cancelled,
    Failed(String),
}

#[derive(Debug, Default)]
pub(super) struct Outcome {
    pub last_saved: Option<(PathBuf, u32)>,
    pub stop: Option<Stop>,
}

impl Control {
    pub fn new(total: u8) -> Self {
        Self {
            total,
            completed: AtomicU8::new(0),
            stop: AtomicBool::new(false),
        }
    }

    pub fn completed(&self) -> u8 {
        self.completed.load(Ordering::Relaxed)
    }

    pub fn stop_requested(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Plan {
    pub fn reserve(folder: &Path, prefix: &str, first_number: u32, count: u8) -> io::Result<Self> {
        if !(MIN_FRAMES..=MAX_FRAMES).contains(&count) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Choose between {MIN_FRAMES} and {MAX_FRAMES} frames."),
            ));
        }
        let mut frames = Vec::with_capacity(usize::from(count));
        let mut next = first_number;
        for index in 0..count {
            let (path, number) = CapturePath::reserve(folder, prefix, next)?;
            frames.push((path, number));
            if index + 1 < count {
                next = number
                    .checked_add(1)
                    .ok_or_else(|| io::Error::other("No sequence number remains."))?;
            }
        }
        Ok(Self { frames })
    }

    /// A capture can return a stop reason after successfully saving its frame.
    pub fn run(
        self,
        control: &Control,
        mut capture: impl FnMut(&Path) -> io::Result<Option<String>>,
        mut read_status: impl FnMut() -> io::Result<()>,
        mut advance: impl FnMut() -> io::Result<()>,
        mut report_progress: impl FnMut(),
    ) -> Outcome {
        let mut outcome = Outcome::default();
        let count = self.frames.len();
        for (index, (reservation, number)) in self.frames.into_iter().enumerate() {
            if control.stop_requested() {
                outcome.stop = Some(Stop::Cancelled);
                break;
            }
            let warning = match capture(&reservation.0) {
                Ok(warning) => warning,
                Err(error) => {
                    outcome.stop = Some(Stop::Failed(format!("Capture failed. {error}")));
                    break;
                }
            };
            outcome.last_saved = Some((reservation.0.clone(), number));
            control.completed.fetch_add(1, Ordering::Relaxed);
            report_progress();
            if let Some(warning) = warning {
                outcome.stop = Some(Stop::Failed(warning));
                break;
            }
            if index + 1 == count {
                break;
            }
            if let Err(stop) =
                wait_for_status(control, STATUS_WAIT, STATUS_POLL_INTERVAL, &mut read_status)
            {
                outcome.stop = Some(stop);
                break;
            }
            if control.stop_requested() {
                outcome.stop = Some(Stop::Cancelled);
                break;
            }
            if let Err(error) = advance() {
                outcome.stop = Some(Stop::Failed(format!(
                    "Film advance failed. Inspect the film position before continuing. {error}"
                )));
                break;
            }
        }
        outcome
    }
}

fn wait_for_status(
    control: &Control,
    limit: Duration,
    interval: Duration,
    mut read_status: impl FnMut() -> io::Result<()>,
) -> Result<(), Stop> {
    let deadline = Instant::now() + limit;
    loop {
        if control.stop_requested() {
            return Err(Stop::Cancelled);
        }
        let result = read_status();
        if control.stop_requested() {
            return Err(Stop::Cancelled);
        }
        let Err(error) = result else { return Ok(()) };
        if error.to_string() != REFLECTA_POST_CAPTURE_STATUS {
            return Err(Stop::Failed(format!("Could not read film status. {error}")));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining <= interval {
            return Err(Stop::Failed(format!(
                "The scanner did not report film status in time. {error}"
            )));
        }
        thread::sleep(interval);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::{Cell, RefCell},
        fs,
    };

    #[test]
    fn captures_before_each_advance_and_leaves_existing_files_intact() {
        let dir = tempfile::tempdir().unwrap();
        let existing = dir.path().join("strip - 002.tiff");
        fs::write(&existing, b"existing").unwrap();
        let plan = Plan::reserve(dir.path(), "strip", 1, 3).unwrap();
        let control = Control::new(3);
        let events = RefCell::new(Vec::new());
        let outcome = plan.run(
            &control,
            |path| {
                events
                    .borrow_mut()
                    .push(path.file_name().unwrap().to_string_lossy().into_owned());
                fs::write(path, b"saved")?;
                Ok(None)
            },
            || Ok(()),
            || {
                events.borrow_mut().push("advance".to_owned());
                Ok(())
            },
            || {},
        );

        assert_eq!(
            events.into_inner(),
            [
                "strip - 001.tiff",
                "advance",
                "strip - 003.tiff",
                "advance",
                "strip - 004.tiff"
            ]
        );
        assert_eq!(control.completed(), 3);
        assert_eq!(outcome.last_saved.unwrap().1, 4);
        assert!(outcome.stop.is_none());
        assert_eq!(fs::read(existing).unwrap(), b"existing");
    }

    #[test]
    fn cancellation_and_failed_advance_leave_completed_files() {
        for cancel in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let plan = Plan::reserve(dir.path(), "strip", 1, 3).unwrap();
            let control = Control::new(3);
            let outcome = plan.run(
                &control,
                |path| {
                    fs::write(path, b"saved")?;
                    if cancel {
                        control.request_stop();
                    }
                    Ok(None)
                },
                || Ok(()),
                || {
                    assert!(!cancel, "a cancelled series moved the film");
                    Err(io::Error::other("unexpected transport index"))
                },
                || {},
            );

            assert_eq!(control.completed(), 1);
            assert_eq!(fs::read(outcome.last_saved.unwrap().0).unwrap(), b"saved");
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
            if cancel {
                assert!(matches!(outcome.stop, Some(Stop::Cancelled)));
            } else {
                assert!(matches!(outcome.stop, Some(Stop::Failed(_))));
            }
        }
    }

    #[test]
    fn busy_status_is_rechecked_before_one_advance() {
        let dir = tempfile::tempdir().unwrap();
        let plan = Plan::reserve(dir.path(), "strip", 1, 2).unwrap();
        let control = Control::new(2);
        let reads = Cell::new(0);
        let advances = Cell::new(0);
        let outcome = plan.run(
            &control,
            |path| {
                fs::write(path, b"saved")?;
                Ok(None)
            },
            || {
                reads.set(reads.get() + 1);
                if reads.get() == 1 {
                    return Err(io::Error::other(REFLECTA_POST_CAPTURE_STATUS));
                }
                Ok(())
            },
            || {
                assert_eq!(reads.get(), 2);
                advances.set(advances.get() + 1);
                Ok(())
            },
            || {},
        );

        assert_eq!(reads.get(), 2);
        assert_eq!(advances.get(), 1);
        assert_eq!(control.completed(), 2);
        assert!(outcome.stop.is_none());
    }

    #[test]
    fn cancellation_during_status_read_stops_before_advance() {
        let dir = tempfile::tempdir().unwrap();
        let plan = Plan::reserve(dir.path(), "strip", 1, 2).unwrap();
        let control = Control::new(2);
        let outcome = plan.run(
            &control,
            |path| {
                fs::write(path, b"saved")?;
                Ok(None)
            },
            || {
                control.request_stop();
                Ok(())
            },
            || panic!("a cancelled series moved the film"),
            || {},
        );

        assert_eq!(control.completed(), 1);
        assert!(matches!(outcome.stop, Some(Stop::Cancelled)));
        assert_eq!(fs::read(outcome.last_saved.unwrap().0).unwrap(), b"saved");
    }

    #[test]
    fn status_timeout_and_unexpected_failure_report_the_driver_diagnostic() {
        let control = Control::new(2);
        let interval = Duration::from_secs(1);
        for (error, message) in [
            (
                REFLECTA_POST_CAPTURE_STATUS,
                "The scanner did not report film status in time.",
            ),
            ("Scanner disconnected.", "Could not read film status."),
        ] {
            let result = wait_for_status(&control, Duration::ZERO, interval, || {
                Err(io::Error::other(error))
            });
            assert!(
                matches!(result, Err(Stop::Failed(text)) if text == format!("{message} {error}"))
            );
        }
    }

    #[test]
    fn a_capture_error_or_saved_frame_warning_prevents_film_advance() {
        for saved in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let plan = Plan::reserve(dir.path(), "strip", 1, 2).unwrap();
            let control = Control::new(2);
            let outcome = plan.run(
                &control,
                |path| {
                    if saved {
                        fs::write(path, b"saved")?;
                        return Ok(Some("Post-scan focus could not be verified.".into()));
                    }
                    Err(io::Error::other("capture failed"))
                },
                || panic!("a failed capture polled for transport readiness"),
                || panic!("a failed capture moved the film"),
                || {},
            );
            assert_eq!(control.completed(), u8::from(saved));
            assert_eq!(outcome.last_saved.is_some(), saved);
            assert!(matches!(outcome.stop, Some(Stop::Failed(_))));
        }
    }
}
