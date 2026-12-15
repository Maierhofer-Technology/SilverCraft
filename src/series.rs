//! Supervised capture with optical registration of full-frame 35 mm color negatives.
//! The device index confirms transport only. It cannot verify image boundaries.
use crate::{
    Carrier, FilmDirection, FilmMove, ScanFocusReport, ScanOptions, ScannerSelection,
    naming::CapturePath,
};
use reflecta_rps10m::worker::{is_post_capture_busy, possible_strip_end, settled_strip_index};
use serde::Serialize;
use std::{
    io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
    thread,
    time::{Duration, Instant},
};

const STATUS_WAIT: Duration = Duration::from_secs(8);
const STATUS_POLL_INTERVAL: Duration = Duration::from_millis(250);

pub struct Plan<'a> {
    pub folder: &'a Path,
    pub prefix: &'a str,
    pub first_number: u32,
    pub focus: Option<u8>,
    pub options: ScanOptions,
}

/// One control per series. A stop request never interrupts a save or a movement.
pub struct Control {
    pub total: Option<u32>,
    completed: AtomicU32,
    stop: AtomicBool,
    stop_signal: Option<Box<dyn Fn() -> bool + Send + Sync>>,
    started: AtomicBool,
    end_observed: AtomicBool,
    activity: std::sync::Mutex<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stop {
    Cancelled,
    CheckFilm(FilmCheck),
    Failed(String),
}

/// An observation that needs the operator's attention. A scanner index is a
/// transport position, never a count of the exposures left on the strip.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum FilmCheck {
    PossibleEnd {
        index: u8,
    },
    ClearFilm {
        index: u8,
    },
    EmptyGate {
        expected_index: Option<u8>,
    },
    ExitGate {
        expected_index: Option<u8>,
    },
    AdvanceUnconfirmed {
        from: u8,
        expected: u8,
        observed: u8,
    },
    PositionChanged {
        expected: u8,
        observed: u8,
    },
}

impl std::fmt::Display for FilmCheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Self::PossibleEnd { index } => write!(
                f,
                "Possible end of the strip at index {index}. No further movement requested. Check the last frame before continuing."
            ),
            Self::ClearFilm { index } => write!(
                f,
                "Clear film at index {index}. Check for a blank exposure or the end of the strip before moving."
            ),
            Self::EmptyGate { expected_index } | Self::ExitGate { expected_index } => {
                f.write_str(if matches!(self, Self::EmptyGate { .. }) {
                    "The gate is empty"
                } else {
                    "Film detected at the exit"
                })?;
                if let Some(index) = expected_index {
                    write!(f, " where strip index {index} was expected")?;
                }
                f.write_str(". Check the strip and the last saved frame before continuing.")
            }
            Self::AdvanceUnconfirmed {
                from,
                expected,
                observed,
            } => write!(
                f,
                "Advance from index {from} unconfirmed. Expected {expected}, observed {observed}. Check for the strip end or a transport problem before moving again."
            ),
            Self::PositionChanged { expected, observed } => write!(
                f,
                "Expected strip index {expected}, observed {observed}. Check the film position before continuing."
            ),
        }
    }
}

/// Only a completed, requested frame count is a confirmed success. A stationary
/// gate or a lost index may indicate the end of the strip or a transport issue.
#[derive(Debug, Default, Serialize)]
pub struct Outcome {
    pub last_saved: Option<(PathBuf, u32)>,
    pub stop: Option<Stop>,
}

impl Control {
    /// Choose a positive frame count or None to continue until the strip stops.
    pub fn new(total: Option<u32>) -> Self {
        Self {
            total,
            completed: AtomicU32::new(0),
            stop: AtomicBool::new(false),
            stop_signal: None,
            started: AtomicBool::new(false),
            end_observed: AtomicBool::new(false),
            activity: Default::default(),
        }
    }

    /// Also observe a request-scoped stop signal at every operation boundary.
    pub(crate) fn with_stop_signal(
        total: Option<u32>,
        signal: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Self {
        Self {
            stop_signal: Some(Box::new(signal)),
            ..Self::new(total)
        }
    }

    pub fn activity(&self) -> String {
        self.activity
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn set_activity(&self, activity: &str) {
        activity.clone_into(&mut self.activity.lock().unwrap_or_else(|e| e.into_inner()));
    }

    pub fn completed(&self) -> u32 {
        self.completed.load(Ordering::Relaxed)
    }

    pub fn stop_requested(&self) -> bool {
        self.stop.load(Ordering::Relaxed) || self.stop_signal.as_ref().is_some_and(|stop| stop())
    }

    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    // An end signal may only appear in the movement receipt. A later
    // normal reading permits saving this frame, never another movement.
    fn observe_end(&self, status: &[u8; 8]) {
        if possible_strip_end(status) {
            self.end_observed.store(true, Ordering::Relaxed);
        }
    }

    fn check_motion(&self, status: &[u8; 8], index: u8) -> Result<(), Stop> {
        self.observe_end(status);
        if self.end_observed.load(Ordering::Relaxed) {
            return Err(Stop::CheckFilm(FilmCheck::PossibleEnd { index }));
        }
        self.check()
    }

    fn check(&self) -> Result<(), Stop> {
        if self.stop_requested() {
            Err(Stop::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// Save each exposure through the normal verified TIFF pipeline. Check the
/// outcome even on Ok: an interrupted run may have already saved useful frames.
pub fn scan_strip(
    scanner: &ScannerSelection,
    plan: Plan<'_>,
    control: &Control,
    progress: impl FnMut(),
) -> io::Result<Outcome> {
    if plan.options.resolution_ppi != 1250 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Choose 1250 ppi for a strip series. High-resolution scans require a stationary frame.",
        ));
    }
    if scanner.carrier != Carrier::FilmStrip
        || !scanner.capabilities.capture
        || !scanner.capabilities.frame_transport
    {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Load a 35 mm strip and refresh its status once the film has settled.",
        ));
    }
    if !scanner.supports_series() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Update the reflecta driver in Settings → Drivers to scan a series with verified advances.",
        ));
    }
    let recipe = scanner.recipe(plan.options, plan.focus)?;
    let _session = crate::DEVICE_OPERATIONS.claim_series(&scanner.location)?;
    let result = plan.run_checked(
        control,
        |path, status, refresh| {
            registered_capture(scanner, &recipe, control, path, status, refresh)
        },
        || scanner.film_status(),
        |index| scanner.advance_from(index),
        progress,
    );
    control.set_activity("");
    result
}

fn failed(error: io::Error) -> Stop {
    Stop::Failed(error.to_string())
}

/// Keep the full gate in memory during registration. The same acquisition
/// that passes the optical check becomes the archive, with no second exposure.
fn registered_capture(
    scanner: &ScannerSelection,
    recipe: &crate::recipes::Recipe,
    control: &Control,
    path: &Path,
    initial_status: [u8; 8],
    refresh: &mut impl FnMut(),
) -> Result<(Option<ScanFocusReport>, u8), Stop> {
    use crate::{
        alignment::{Action, Alignment},
        registration,
    };
    let mut index = initial_status[2];
    let mut alignment = Alignment::new(index == 0 && control.completed() == 0);
    let output = crate::prepare_output(path).map_err(failed)?;
    loop {
        control.check()?;
        control.set_activity(&format!("Finding frame edges at index {index}"));
        refresh();
        control.check()?;
        let capture = scanner.capture(recipe).map_err(failed)?;
        // The native IR profile sets focus 1 for every acquisition. Both
        // physical tests read 0 afterward at the same index. Keep that
        // observation distinct from a stable manual-focus reading.
        if recipe.native_infrared()
            && !capture.focus.as_ref().is_some_and(|f| {
                f.requested == 1
                    && f.before_scan.current == 1
                    && f.before_scan.relative_index == index
                    && f.release_warning.is_none()
                    && f.after_scan.as_ref().is_ok_and(|after| {
                        after.relative_index == index && matches!(after.current, 0 | 1)
                    })
            })
        {
            return Err(Stop::Failed("Infrared scan position or focus could not be confirmed. Inspect the strip before continuing.".into()));
        }
        let frame = &capture.frame;
        let gate = registration::assess(frame.width(), frame.height(), frame.samples());
        let action = alignment.observe(gate).map_err(|why| match gate {
            registration::Gate::ClearBase => Stop::CheckFilm(FilmCheck::ClearFilm { index }),
            _ => Stop::Failed(format!(
                "Strip index {index}. {why} No further motion requested."
            )),
        })?;
        if action == Action::Save {
            control.set_activity("Verifying TIFF");
            refresh();
            let report = match recipe.crop_um {
                None => crate::write_capture(&capture, recipe, path, output),
                Some(area) => {
                    let roi =
                        crate::pixel_area(area, recipe.resolution_ppi, recipe.width, recipe.height)
                            .map_err(failed)?;
                    crate::write_cropped_capture(&capture, recipe, roi, path, output)
                }
            }
            .map_err(failed)?;
            control.set_activity("");
            return Ok((report.focus, index));
        }
        // Never move if the operator stopped, the source changed, or a
        // requested manual focus could not be verified on a search image.
        control.check()?;
        if !recipe.native_infrared()
            && recipe.strip_focus.is_some()
            && !capture
                .focus
                .as_ref()
                .is_some_and(|f| f.matched_before_and_after() && f.release_warning.is_none())
        {
            return Err(Stop::Failed(
                "Manual focus changed during registration. Check the focus before continuing."
                    .into(),
            ));
        }
        let status = wait_for_status(control, STATUS_WAIT, STATUS_POLL_INTERVAL, || {
            scanner.film_status()
        })?;
        check_position(status, Some(index))?;
        control.check_motion(&status, index)?;
        match action {
            Action::SkipLeader => {
                control.set_activity("Advancing past clear leader");
                refresh();
                control.check()?;
                let next = index
                    .checked_add(1)
                    .ok_or_else(|| Stop::Failed("No next position.".into()))?;
                confirm_advance(
                    control,
                    scanner.advance_from(index).map_err(failed)?,
                    index,
                    next,
                )?;
                index = next;
            }
            Action::Forward(steps) => {
                control.set_activity(&format!("Aligning frame · {steps} fine steps"));
                refresh();
                control.check()?;
                let step = scanner
                    .request_motion(
                        FilmDirection::Next,
                        crate::DriverCommand::NudgeFrom {
                            expected_index: index,
                            next: true,
                            steps,
                        },
                    )
                    .map_err(failed)?;
                confirm_advance(control, step, index, index)?;
            }
            Action::Save => unreachable!(),
        }
        control.check()?;
        let current = scanner.film_status().map_err(status_failure)?;
        check_position(current, Some(index))?;
        control.observe_end(&current);
    }
}

impl Plan<'_> {
    fn reserve(&self, number: u32) -> io::Result<(CapturePath, u32)> {
        let (reservation, number) = CapturePath::reserve(self.folder, self.prefix, number)?;
        // Check the folder is still writable before moving. The capture itself
        // checks again and publishes without overwriting a competing writer.
        drop(crate::prepare_output(&reservation.0)?);
        Ok((reservation, number))
    }

    #[cfg(test)]
    fn run(
        &self,
        control: &Control,
        mut capture: impl FnMut(&Path) -> io::Result<Option<ScanFocusReport>>,
        read_status: impl FnMut() -> io::Result<[u8; 8]>,
        advance: impl FnMut(u8) -> io::Result<FilmMove>,
        progress: impl FnMut(),
    ) -> io::Result<Outcome> {
        self.run_checked(
            control,
            |path, status, _| {
                capture(path)
                    .map(|report| (report, status[2]))
                    .map_err(|error| Stop::Failed(format!("Capture failed. {error}")))
            },
            read_status,
            advance,
            progress,
        )
    }

    fn run_checked<P: FnMut()>(
        &self,
        control: &Control,
        mut capture: impl FnMut(&Path, [u8; 8], &mut P) -> Result<(Option<ScanFocusReport>, u8), Stop>,
        mut read_status: impl FnMut() -> io::Result<[u8; 8]>,
        mut advance: impl FnMut(u8) -> io::Result<FilmMove>,
        mut progress: P,
    ) -> io::Result<Outcome> {
        if control.total == Some(0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Choose a positive frame count or scan until the strip ends.",
            ));
        }
        if control.started.swap(true, Ordering::Relaxed) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Start a new series after checking the film position.",
            ));
        }

        let first = self.reserve(self.first_number)?;
        let mut outcome = Outcome::default();
        let run = || -> Result<(), Stop> {
            let mut destination = first;
            let mut expected = None;
            loop {
                control.check()?;
                let initial = read_status().map_err(status_failure)?;
                check_position(initial, expected)?;
                control.observe_end(&initial);
                control.check()?;
                let (reservation, number) = destination;
                let (report, index) = capture(&reservation.0, initial, &mut progress)?;
                outcome.last_saved = Some((reservation.0.clone(), number));
                drop(reservation);
                control.completed.fetch_add(1, Ordering::Relaxed);
                progress();
                // Native IR checks both readings and the index before saving.
                if !self.options.infrared {
                    check_focus(self.focus, report)?;
                }
                control.check()?;

                let next = if control.total == Some(control.completed()) {
                    None
                } else {
                    let next_index = index.checked_add(1).ok_or_else(|| {
                        Stop::Failed(
                            "Strip index 255 has no next position. Inspect the film gate.".into(),
                        )
                    })?;
                    let next_number = number
                        .checked_add(1)
                        .ok_or_else(|| Stop::Failed("No sequence number remains.".into()))?;
                    let target = self.reserve(next_number).map_err(|error| {
                        Stop::Failed(format!("Could not reserve the next TIFF. {error}"))
                    })?;
                    Some((target, next_index))
                };
                let status =
                    wait_for_status(control, STATUS_WAIT, STATUS_POLL_INTERVAL, &mut read_status)?;
                check_position(status, Some(index))?;
                let Some((target, next_index)) = next else {
                    return Ok(());
                };
                control.check_motion(&status, index)?;
                destination = target;
                let step = advance(index).map_err(|error| {
                    Stop::Failed(format!(
                        "Film advance failed. Inspect the film position before continuing. {error}"
                    ))
                })?;
                confirm_advance(control, step, index, next_index)?;
                expected = Some(next_index);
            }
        };
        outcome.stop = run().err();
        Ok(outcome)
    }
}

fn check_focus(requested: Option<u8>, report: Option<ScanFocusReport>) -> Result<(), Stop> {
    match (requested, report) {
        // The profile checks focus before exposure and returns no manual reading.
        (None, None) => Ok(()),
        (Some(position), Some(report))
            if report.requested == position
                && report.before_scan == position
                && report.after_scan == Some(position)
                && report.matched_before_and_after
                && report.warning.is_none() =>
        {
            Ok(())
        }
        (_, report) => Err(Stop::Failed(report.and_then(|r| r.warning).unwrap_or_else(
            || "Focus could not be verified. Inspect the saved frame before continuing.".into(),
        ))),
    }
}

fn read_position(status: [u8; 8], expected: Option<u8>) -> Result<u8, Stop> {
    let Some(index) = settled_strip_index(&status) else {
        return Err(match Carrier::from_gate(status) {
            Carrier::Empty => Stop::CheckFilm(FilmCheck::EmptyGate {
                expected_index: expected,
            }),
            Carrier::ExitGate => Stop::CheckFilm(FilmCheck::ExitGate {
                expected_index: expected,
            }),
            Carrier::RestartRequired => Stop::Failed(
                "Scanner fault (0x4d). When idle, clear the left exit before restarting. The scanner can eject the strip. Reload and verify alignment.".into(),
            ),
            _ => Stop::Failed(
                "No settled strip detected. Inspect the gate and refresh the film status.".into(),
            ),
        });
    };
    Ok(index)
}

fn check_position(status: [u8; 8], expected: Option<u8>) -> Result<u8, Stop> {
    let index = read_position(status, expected)?;
    if let Some(expected) = expected
        && expected != index
    {
        return Err(Stop::CheckFilm(FilmCheck::PositionChanged {
            expected,
            observed: index,
        }));
    }
    Ok(index)
}

fn confirm_advance(control: &Control, step: FilmMove, from: u8, to: u8) -> Result<(), Stop> {
    if !matches!(step.direction, FilmDirection::Next)
        || settled_strip_index(&step.status_before) != Some(from)
    {
        return Err(Stop::Failed(format!(
            "The movement receipt does not match the request at strip index {from}. Inspect the gate before continuing."
        )));
    }
    let observed = read_position(step.status_after, Some(to))?;
    control.observe_end(&step.status_after);
    if !step.expected_index_reported || observed != to {
        // A fine adjustment must keep the same index. Its direction and
        // distance are verified optically on the next exposure.
        return Err(if from == to {
            Stop::Failed(format!(
                "Fine positioning at index {from} unconfirmed. Inspect the film gate."
            ))
        } else {
            Stop::CheckFilm(FilmCheck::AdvanceUnconfirmed {
                from,
                expected: to,
                observed,
            })
        });
    }
    Ok(())
}

fn status_failure(error: io::Error) -> Stop {
    Stop::Failed(format!("Could not read film status. {error}"))
}

/// Retry only the known read-only busy response immediately after capture.
fn wait_for_status(
    control: &Control,
    limit: Duration,
    interval: Duration,
    mut read_status: impl FnMut() -> io::Result<[u8; 8]>,
) -> Result<[u8; 8], Stop> {
    let deadline = Instant::now() + limit;
    loop {
        control.check()?;
        let result = read_status();
        control.check()?;
        let error = match result {
            Ok(status) => return Ok(status),
            Err(error) if is_post_capture_busy(&error) => error,
            Err(error) => return Err(status_failure(error)),
        };
        if deadline.saturating_duration_since(Instant::now()) <= interval {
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
    use reflecta_rps10m::worker::{EMPTY_STATUS, LEFT_EXIT_STATUS, MOUNTED_STATUS, STARTUP_STATUS};
    use std::{cell::Cell, fs, io::Write};

    fn plan(folder: &Path) -> Plan<'_> {
        Plan {
            folder,
            prefix: "strip",
            first_number: 1,
            focus: None,
            options: ScanOptions::default(),
        }
    }

    fn status(index: u8) -> [u8; 8] {
        [0, 0, index, 0, 30, 0, 0x0d, 1]
    }

    fn step(from: u8, to: u8) -> FilmMove {
        FilmMove {
            direction: FilmDirection::Next,
            status_before: status(from),
            status_after: status(to),
            expected_index_reported: true,
        }
    }

    fn save(path: &Path) -> io::Result<Option<ScanFocusReport>> {
        fs::File::create_new(path)?.write_all(b"synthetic")?;
        Ok(None)
    }

    #[test]
    fn last_image_is_saved_before_automatic_transport_stops_on_either_reading() {
        for (index, total, before, after) in [
            (4, None, true, true),
            (5, Some(3), false, true),
            (5, None, true, false),
            (4, Some(1), true, true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let control = Control::new(total);
            let mut readings = [before, after].into_iter();
            let result = plan(dir.path())
                .run(
                    &control,
                    save,
                    || {
                        let flags = if readings.next().unwrap() { 0x35 } else { 0x15 };
                        Ok([0, 0, index, 0, 30, 0, flags, 0])
                    },
                    |_| panic!("never advance past the last image"),
                    || {},
                )
                .unwrap();
            assert_eq!(control.completed(), 1);
            assert!(result.last_saved.unwrap().0.is_file());
            if total == Some(1) {
                assert!(result.stop.is_none());
            } else {
                assert!(
                    matches!(result.stop,Some(Stop::CheckFilm(FilmCheck::PossibleEnd {index: n})) if n == index)
                );
            }
        }
    }

    #[test]
    fn transient_end_in_advance_receipt_allows_the_frame_but_no_more_motion() {
        let dir = tempfile::tempdir().unwrap();
        let control = Control::new(None);
        let mut positions = [2, 2, 3, 3].into_iter();
        let outcome = plan(dir.path())
            .run(
                &control,
                save,
                || Ok(status(positions.next().unwrap())),
                |from| {
                    assert_eq!(from, 2);
                    let mut receipt = step(2, 3);
                    receipt.status_after = [0, 0, 3, 0, 30, 0, 0x35, 0];
                    Ok(receipt)
                },
                || {},
            )
            .unwrap();
        assert_eq!(control.completed(), 2);
        assert!(matches!(
            outcome.stop,
            Some(Stop::CheckFilm(FilmCheck::PossibleEnd { index: 3 }))
        ));
    }

    #[test]
    fn transient_end_during_alignment_prevents_another_correction() {
        let control = Control::new(None);
        control.observe_end(&[0, 0, 4, 0, 30, 0, 0x35, 0]);
        assert!(matches!(
            control.check_motion(&status(4), 4),
            Err(Stop::CheckFilm(FilmCheck::PossibleEnd { index: 4 }))
        ));
    }

    #[test]
    fn one_verified_frame_needs_no_transport_even_at_the_last_index() {
        let dir = tempfile::tempdir().unwrap();
        let mut plan = plan(dir.path());
        plan.focus = Some(7);
        let control = Control::new(Some(1));
        let outcome = plan
            .run(
                &control,
                |path| {
                    crate::export_replay(path)?;
                    Ok(Some(ScanFocusReport {
                        requested: 7,
                        before_scan: 7,
                        after_scan: Some(7),
                        same_strip_index: true,
                        matched_before_and_after: true,
                        warning: None,
                    }))
                },
                || Ok(status(255)),
                |_| panic!("unexpected movement after the final capture"),
                || {},
            )
            .unwrap();
        assert!(outcome.stop.is_none());
        assert_eq!(control.completed(), 1);
        let (path, number) = outcome.last_saved.unwrap();
        assert_eq!(number, 1);
        assert!(crate::is_synthetic_tiff(&path));
        assert_eq!(
            crate::open_rgb16_tiff(&path).unwrap(),
            scanner_interface::replay_frame()
        );
    }

    #[test]
    fn long_series_reserves_one_name_before_each_step_and_stops_on_the_last_frame() {
        let dir = tempfile::tempdir().unwrap();
        let existing = dir.path().join("strip - 002.tiff");
        fs::write(&existing, b"existing").unwrap();
        let control = Control::new(Some(64));
        let index = Cell::new(11);
        let mut reads = 0;
        let mut updates = 0;
        let outcome = plan(dir.path())
            .run(
                &control,
                |path| {
                    assert_eq!(u32::from(index.get()), 11 + control.completed());
                    save(path)
                },
                || {
                    reads += 1;
                    Ok(status(index.get()))
                },
                |expected| {
                    assert_eq!(expected, index.get());
                    // The next free name is reserved during movement, but the
                    // following one is still available to other scanner tabs.
                    let saved = control.completed();
                    let (_, available) = CapturePath::reserve(dir.path(), "strip", saved + 1)?;
                    assert_eq!(available, saved + 3);
                    let from = index.get();
                    index.set(from + 1);
                    Ok(step(from, from + 1))
                },
                || updates += 1,
            )
            .unwrap();

        assert_eq!(index.get(), 74);
        assert_eq!(reads, 128);
        assert_eq!(updates, 64);
        assert_eq!(control.completed(), 64);
        assert_eq!(outcome.last_saved.unwrap().1, 65);
        assert!(outcome.stop.is_none());
        assert_eq!(fs::read(existing).unwrap(), b"existing");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 65);
    }

    #[test]
    fn unknown_length_stops_at_an_unconfirmed_step_without_claiming_success() {
        let dir = tempfile::tempdir().unwrap();
        let control = Control::new(None);
        let index = Cell::new(0);
        let mut moves = 0;
        let outcome = plan(dir.path())
            .run(
                &control,
                save,
                || Ok(status(index.get())),
                |_| {
                    moves += 1;
                    let from = index.get();
                    if from == 48 {
                        return Ok(FilmMove {
                            expected_index_reported: false,
                            ..step(from, from)
                        });
                    }
                    index.set(from + 1);
                    Ok(step(from, from + 1))
                },
                || {},
            )
            .unwrap();
        assert_eq!(moves, 49);
        assert_eq!(control.completed(), 49);
        assert!(matches!(
            outcome.stop,
            Some(Stop::CheckFilm(FilmCheck::AdvanceUnconfirmed {
                from: 48,
                expected: 49,
                observed: 48
            }))
        ));
        assert_eq!(
            fs::read(outcome.last_saved.unwrap().0).unwrap(),
            b"synthetic"
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 49);
    }

    #[test]
    fn invalid_count_or_folder_stops_before_device_access() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing");
        for (folder, count) in [(dir.path(), Some(0)), (missing.as_path(), None)] {
            let result = plan(folder).run(
                &Control::new(count),
                |_| panic!("unexpected capture"),
                || panic!("unexpected status request"),
                |_| panic!("unexpected movement"),
                || panic!("unexpected progress"),
            );
            assert!(result.is_err());
        }
    }

    #[test]
    fn client_cancellation_during_capture_preserves_the_file_and_prevents_advance() {
        let dir = tempfile::tempdir().unwrap();
        let cancelled = std::sync::Arc::new(AtomicBool::new(false));
        let token = cancelled.clone();
        let control = Control::with_stop_signal(None, move || token.load(Ordering::Acquire));
        let outcome = plan(dir.path())
            .run(
                &control,
                |path| {
                    cancelled.store(true, Ordering::Release);
                    save(path)
                },
                || Ok(status(0)),
                |_| panic!("unexpected advance after request cancellation"),
                || {},
            )
            .unwrap();
        assert_eq!(control.completed(), 1);
        assert!(matches!(outcome.stop, Some(Stop::Cancelled)));
        assert_eq!(
            fs::read(outcome.last_saved.unwrap().0).unwrap(),
            b"synthetic"
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn cancellation_before_capture_after_saving_or_during_transport_prevents_the_next_action() {
        for cancel_at in 0..=4 {
            let dir = tempfile::tempdir().unwrap();
            let control = Control::new(None);
            let mut reads = 0;
            let mut moves = 0;
            if cancel_at == 0 {
                control.request_stop();
            }
            let outcome = plan(dir.path())
                .run(
                    &control,
                    save,
                    || {
                        reads += 1;
                        if (cancel_at == 1 && reads == 1) || (cancel_at == 3 && reads == 2) {
                            control.request_stop();
                        }
                        Ok(status(0))
                    },
                    |_| {
                        moves += 1;
                        control.request_stop();
                        Ok(step(0, 1))
                    },
                    || {
                        if cancel_at == 2 {
                            control.request_stop();
                        }
                    },
                )
                .unwrap();
            assert!(matches!(outcome.stop, Some(Stop::Cancelled)));
            assert_eq!(control.completed(), u32::from(cancel_at >= 2));
            assert_eq!(moves, i32::from(cancel_at == 4));
            assert_eq!(reads, [0, 1, 1, 2, 2][cancel_at]);
            assert_eq!(
                fs::read_dir(dir.path()).unwrap().count(),
                usize::from(cancel_at >= 2)
            );
        }
    }

    #[test]
    fn unverified_or_changed_status_prevents_capture_or_motion() {
        for invalid in [
            STARTUP_STATUS,
            MOUNTED_STATUS,
            EMPTY_STATUS,
            LEFT_EXIT_STATUS,
            [0; 8],
        ] {
            let dir = tempfile::tempdir().unwrap();
            let outcome = plan(dir.path())
                .run(
                    &Control::new(None),
                    |_| panic!("unexpected capture"),
                    || Ok(invalid),
                    |_| panic!("unexpected movement"),
                    || {},
                )
                .unwrap();
            match invalid {
                EMPTY_STATUS => assert!(matches!(
                    outcome.stop,
                    Some(Stop::CheckFilm(FilmCheck::EmptyGate {
                        expected_index: None
                    }))
                )),
                LEFT_EXIT_STATUS => assert!(matches!(
                    outcome.stop,
                    Some(Stop::CheckFilm(FilmCheck::ExitGate {
                        expected_index: None
                    }))
                )),
                _ => assert!(matches!(outcome.stop, Some(Stop::Failed(_)))),
            }
            assert!(outcome.last_saved.is_none());
        }
        for after in [status(9), EMPTY_STATUS, LEFT_EXIT_STATUS] {
            let dir = tempfile::tempdir().unwrap();
            let mut reads = [status(8), after].into_iter();
            let outcome = plan(dir.path())
                .run(
                    &Control::new(None),
                    save,
                    || Ok(reads.next().unwrap()),
                    |_| panic!("advanced from an unverified position"),
                    || {},
                )
                .unwrap();
            let reason = match after {
                EMPTY_STATUS => FilmCheck::EmptyGate {
                    expected_index: Some(8),
                },
                LEFT_EXIT_STATUS => FilmCheck::ExitGate {
                    expected_index: Some(8),
                },
                _ => FilmCheck::PositionChanged {
                    expected: 8,
                    observed: 9,
                },
            };
            assert!(matches!(outcome.stop, Some(Stop::CheckFilm(check)) if check == reason));
            assert_eq!(
                fs::read(outcome.last_saved.unwrap().0).unwrap(),
                b"synthetic"
            );
        }
    }

    #[test]
    fn a_failed_or_misreported_step_is_never_retried() {
        for receipt in [
            Err(io::Error::other("disconnected")),
            Ok(step(1, 2)),
            Ok(step(0, 2)),
            Ok(FilmMove {
                status_after: LEFT_EXIT_STATUS,
                ..step(0, 1)
            }),
            Ok(FilmMove {
                expected_index_reported: false,
                ..step(0, 1)
            }),
            Ok(FilmMove {
                direction: FilmDirection::Previous,
                ..step(0, 1)
            }),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let expected_check = match &receipt {
                Ok(step) if step.status_after == LEFT_EXIT_STATUS => Some(FilmCheck::ExitGate {
                    expected_index: Some(1),
                }),
                Ok(step)
                    if step.status_before == status(0)
                        && matches!(step.direction, FilmDirection::Next) =>
                {
                    Some(FilmCheck::AdvanceUnconfirmed {
                        from: 0,
                        expected: 1,
                        observed: step.status_after[2],
                    })
                }
                _ => None,
            };
            let mut once = Some(receipt);
            let mut reads = 0;
            let outcome = plan(dir.path())
                .run(
                    &Control::new(Some(2)),
                    save,
                    || {
                        reads += 1;
                        Ok(status(0))
                    },
                    |_| once.take().expect("repeated movement"),
                    || {},
                )
                .unwrap();
            assert_eq!(reads, 2);
            assert!(once.is_none());
            match expected_check {
                Some(reason) => {
                    assert!(matches!(outcome.stop, Some(Stop::CheckFilm(check)) if check == reason))
                }
                None => assert!(matches!(outcome.stop, Some(Stop::Failed(_)))),
            }
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn a_confirmed_step_still_requires_a_fresh_matching_status_before_capturing() {
        let dir = tempfile::tempdir().unwrap();
        let mut reads = [status(2), status(2), status(4)].into_iter();
        let control = Control::new(Some(2));
        let outcome = plan(dir.path())
            .run(
                &control,
                save,
                || Ok(reads.next().unwrap()),
                |_| Ok(step(2, 3)),
                || {},
            )
            .unwrap();
        assert_eq!(control.completed(), 1);
        assert!(matches!(
            outcome.stop,
            Some(Stop::CheckFilm(FilmCheck::PositionChanged {
                expected: 3,
                observed: 4
            }))
        ));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn index_and_filename_boundaries_preserve_the_last_frame_without_moving() {
        for (index, number) in [(u8::MAX, 1), (10, u32::MAX)] {
            let dir = tempfile::tempdir().unwrap();
            let mut plan = plan(dir.path());
            plan.first_number = number;
            let control = Control::new(Some(u32::MAX));
            let outcome = plan
                .run(
                    &control,
                    save,
                    || Ok(status(index)),
                    |_| panic!("advanced beyond a boundary"),
                    || {},
                )
                .unwrap();
            assert_eq!(control.completed(), 1);
            assert_eq!(outcome.last_saved.unwrap().1, number);
            assert!(matches!(outcome.stop, Some(Stop::Failed(_))));
        }
    }

    #[test]
    fn failure_to_reserve_a_writable_destination_prevents_movement() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("original");
        let moved = dir.path().join("moved");
        fs::create_dir(&folder).unwrap();
        let outcome = plan(&folder)
            .run(
                &Control::new(None),
                save,
                || Ok(status(3)),
                |_| panic!("advanced after output folder disappeared"),
                || fs::rename(&folder, &moved).unwrap(),
            )
            .unwrap();
        assert!(matches!(outcome.stop, Some(Stop::Failed(text)) if text.contains("reserve")));
        assert_eq!(
            fs::read(moved.join("strip - 001.tiff")).unwrap(),
            b"synthetic"
        );
    }

    #[test]
    fn capture_failure_or_uncertain_manual_focus_never_retries_or_advances() {
        for scenario in 0..=3 {
            let dir = tempfile::tempdir().unwrap();
            let control = Control::new(Some(2));
            let mut plan = plan(dir.path());
            plan.focus = Some(7);
            let mut attempts = 0;
            let outcome = plan
                .run(
                    &control,
                    |path| {
                        attempts += 1;
                        if scenario == 0 {
                            return Err(io::Error::other("capture failed"));
                        }
                        save(path)?;
                        if scenario == 1 {
                            return Ok(None);
                        }
                        Ok(Some(ScanFocusReport {
                            requested: 7,
                            before_scan: 7,
                            after_scan: Some(if scenario == 2 { 9 } else { 7 }),
                            same_strip_index: true,
                            matched_before_and_after: scenario != 2,
                            warning: (scenario == 3).then(|| "Release warning".into()),
                        }))
                    },
                    || Ok(status(2)),
                    |_| panic!("unexpected movement"),
                    || {},
                )
                .unwrap();
            assert_eq!(attempts, 1);
            assert_eq!(control.completed(), u32::from(scenario != 0));
            assert!(matches!(outcome.stop, Some(Stop::Failed(_))));
            assert_eq!(outcome.last_saved.is_some(), scenario != 0);
        }
    }

    #[test]
    fn only_a_known_post_capture_busy_reply_is_polled_with_a_deadline() {
        let control = Control::new(None);
        let busy = "Command 0xdd returned status 0x08, expected 0x01";
        let mut replies = [Err(io::Error::other(busy)), Ok(status(4))].into_iter();
        assert_eq!(
            wait_for_status(&control, STATUS_WAIT, Duration::ZERO, || replies
                .next()
                .unwrap())
            .unwrap(),
            status(4)
        );
        for (error, message) in [(busy, "in time"), ("Disconnected", "Could not read")] {
            let result = wait_for_status(&control, Duration::ZERO, STATUS_POLL_INTERVAL, || {
                Err(io::Error::other(error))
            });
            assert!(
                matches!(result, Err(Stop::Failed(text)) if text.contains(message) && text.contains(error))
            );
        }
    }
}
