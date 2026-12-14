mod app_update;
mod capture_preview;
mod density;
mod folder;
mod frame_editor;
mod packages;
mod recipes;
mod retouch;
mod ribbon;
mod series;
mod settings;
mod start;
mod theme;

use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, RichText, Stroke, TextureHandle, Ui, pos2, vec2,
};
use reflecta_rps10m::calibration::ShadingCalibration;
use reflecta_rps10m::film_nudge::{MAX_NUDGE_STEPS, NOMINAL_STEP_MM};
use ribbon::{Icon, Mode};
use scanner_interface::{RawFrame, replay_frame};
use silvercraft::{
    Carrier, FilmDirection, FocusReport, NudgeReport, ScanArea, ScanFocusReport, ScanOptions,
    ScannerCandidate, ScannerSelection, export_replay, naming, open_rgb16_tiff_with_shading,
    project_frames, scanner_candidates,
};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    thread::JoinHandle,
    time::Duration,
};

// Zenity starts in the requested directory. Probe the hint off the UI
// thread because even a metadata lookup can hang on a disconnected mount.
fn dialog_directory(path: Option<&Path>) -> Option<&Path> {
    static PROBE: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);
    check_directory(path?, &PROBE, Duration::from_millis(150), Path::is_dir)
}

fn check_directory<'a>(
    path: &'a Path,
    probe: &Mutex<Option<JoinHandle<()>>>,
    timeout: Duration,
    check: impl FnOnce(&Path) -> bool + Send + 'static,
) -> Option<&'a Path> {
    // At most one outstanding lookup across all tabs. If a probe times out,
    // leave its handle here and skip further lookups until the OS returns.
    let mut pending = probe.try_lock().ok()?;
    if pending.as_ref().is_some_and(|job| !job.is_finished()) {
        return None;
    }
    let folder = path.to_owned();
    let (send, receive) = mpsc::channel();
    let worker = std::thread::Builder::new()
        .name("dialog-directory".into())
        .spawn(move || {
            let _ = send.send(check(&folder));
        })
        .ok()?;
    match receive.recv_timeout(timeout) {
        Ok(valid) => valid.then_some(path),
        Err(_) => {
            *pending = Some(worker);
            None
        }
    }
}

type ShowDialog = Box<dyn FnOnce(&mut Workspace, &egui::Context, Option<&Path>) + Send>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum DialogState {
    Idle,
    Checking,
    Deferred,
}

enum Operation {
    ShowDialog(Option<PathBuf>, ShowDialog),
    Saved {
        path: PathBuf,
        focus: Option<ScanFocusReport>,
    },
    CaptureReady(Box<capture_preview::Ready>),
    SeriesFinished(series::Outcome),
    RepairReady(Box<retouch::ResultFrame>),
    Paired(PathBuf),
    RepairedCopy(PathBuf),
    DngExported {
        path: PathBuf,
        infrared_in_source: bool,
    },
    Moved(silvercraft::FilmMove),
    Nudged(NudgeReport),
    Focus {
        report: FocusReport,
        requested: Option<u8>,
    },
    Preview {
        frame: RawFrame,
        carrier: Carrier,
    },
    Edited {
        count: usize,
        selected: Option<PathBuf>,
        error: Option<String>,
    },
    Inventory(Vec<ScannerCandidate>),
    Connected(Box<ScannerSelection>),
}

pub fn launch(paths: Vec<PathBuf>, folder: Option<PathBuf>) -> eframe::Result {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"))
        .expect("the bundled SilverCraft icon must be a PNG");
    let viewport = egui::ViewportBuilder::default()
        .with_title("SilverCraft")
        .with_inner_size([1160.0, 740.0])
        .with_min_inner_size([780.0, 530.0])
        .with_icon(icon);
    #[cfg(target_os = "macos")]
    let viewport = viewport
        .with_fullsize_content_view(true)
        .with_titlebar_shown(false)
        .with_title_shown(false);
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    let update = Arc::new(Mutex::new(None));
    let install_on_exit = Arc::clone(&update);
    let result = eframe::run_native(
        "SilverCraft",
        options,
        Box::new(move |cc| {
            Ok(Box::new(SilverCraft::new(
                &cc.egui_ctx,
                paths,
                folder,
                install_on_exit,
            )))
        }),
    );
    let pending = update
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take();
    if result.is_ok()
        && let Some(pending) = pending
        && let Err(error) = pending.apply()
    {
        app_update::show_failure(&error);
    }
    result
}

pub fn install_rps_driver() -> io::Result<String> {
    install_scanner_driver(silvercraft::driver_packages::Driver::ReflectaRps10m)
}

pub fn install_epson_driver() -> io::Result<String> {
    install_scanner_driver(silvercraft::driver_packages::Driver::EpsonV850)
}

fn install_scanner_driver(driver: silvercraft::driver_packages::Driver) -> io::Result<String> {
    let store = packages::driver_store(driver)?;
    let model = driver.model();
    let available = store.check()?.ok_or_else(|| {
        io::Error::other(format!(
            "No compatible {model} scanner driver package is available."
        ))
    })?;
    if let Some(installed) = store.installed()?
        && !silvercraft::driver_packages::update_available(&installed.package, &available)
    {
        return Ok(format!(
            "{model} driver v{} is installed.",
            installed.package.version
        ));
    }
    let installed = store.install(available)?;
    Ok(format!(
        "Installed {model} driver v{}.",
        installed.package.version
    ))
}

#[derive(Default)]
enum FrameSource {
    #[default]
    Empty,
    File(PathBuf),
    Preview,
    Replay,
}

fn positive_original(carrier: Option<Carrier>) -> bool {
    matches!(
        carrier,
        Some(Carrier::MountedSlide | Carrier::EpsonReflective)
    )
}

// Estimate the positive proof once from the original scan. Reuse its lookup
// tables for every repaired view so local changes cannot shift the whole proof.
struct FilmProof(Option<[Vec<u8>; 3]>);

impl FilmProof {
    fn new(invert: bool, limits: [(f32, f32); 3]) -> Self {
        Self(invert.then(|| {
            limits.map(|(low, high)| {
                let range = ((high + 1.0) / (low + 1.0)).ln();
                (0..=u16::MAX)
                    .map(|value| {
                        let density = ((high + 1.0) / (f32::from(value) + 1.0)).ln();
                        (255.0 * (density / range).clamp(0.0, 1.0).sqrt()) as u8
                    })
                    .collect()
            })
        }))
    }

    fn color(&self, x: usize, pixel: [u16; 3], shading: Option<&ShadingCalibration>) -> Color32 {
        let [r, g, b] = if let Some(table) = &self.0 {
            let pixel = shading.map_or(pixel, |calibration| calibration.correct_pixel(x, pixel));
            std::array::from_fn(|c| table[c][usize::from(pixel[c])])
        } else {
            pixel.map(|value| (value >> 8) as u8)
        };
        Color32::from_rgb(r, g, b)
    }
}

#[derive(Clone)]
struct Histogram {
    bins: [[usize; 64]; 3],
    measurements: silvercraft::measurements::Measurements,
    proof_limits: [(f32, f32); 3],
    synthetic: bool,
}

impl Histogram {
    fn measure(frame: &RawFrame, shading: Option<&ShadingCalibration>) -> Self {
        let measurements = silvercraft::measurements::measure(frame);
        let width = frame.width() as usize;
        let shading = shading.filter(|c| c.columns().len() == width);
        // Only the film-base estimate uses corrected values. Keep both the
        // histogram and the numerical table in original sample coordinates.
        let mut bins = [[0_usize; 64]; 3];
        let mut proof_bins = [[0_usize; 1024]; 3];
        for row in frame.samples().chunks_exact(width * 3) {
            for (x, &pixel) in row.as_chunks::<3>().0.iter().enumerate() {
                let corrected = if let Some(calibration) = shading {
                    for (hist, value) in bins.iter_mut().zip(pixel) {
                        hist[usize::from(value >> 10)] += 1;
                    }
                    calibration.correct_pixel(x, pixel)
                } else {
                    pixel
                };
                for (hist, value) in proof_bins.iter_mut().zip(corrected) {
                    hist[usize::from(value >> 6)] += 1;
                }
            }
        }
        if shading.is_none() {
            for (bins, hist) in bins.iter_mut().zip(&proof_bins) {
                *bins = std::array::from_fn(|i| hist[i * 16..(i + 1) * 16].iter().sum());
            }
        }
        let n = measurements.pixels;
        let proof_limits = proof_bins.map(|hist| {
            let quantile = |target: usize| {
                let mut sum = 0;
                let index = hist
                    .iter()
                    .position(|v| {
                        sum += v;
                        sum > target
                    })
                    .unwrap_or(1023);
                (index * 64 + 32) as f32
            };
            let low = quantile(n / 200);
            (low, quantile(n - 1 - n / 200).max(low + 1.0))
        });
        Self {
            bins,
            measurements,
            proof_limits,
            synthetic: false,
        }
    }

    fn channel_table(&self, ui: &mut Ui, colors: [Color32; 3]) {
        let palette = theme::palette(ui);
        let channels = self.measurements.channels.each_ref();
        let rows = [
            ("Min", channels.map(|c| usize::from(c.min))),
            ("P1", channels.map(|c| usize::from(c.p01))),
            ("P50", channels.map(|c| usize::from(c.median))),
            ("P99", channels.map(|c| usize::from(c.p99))),
            ("Max", channels.map(|c| usize::from(c.max))),
            ("At 0", channels.map(|c| c.at_zero)),
            ("At 65535", channels.map(|c| c.at_full)),
            ("Distinct", channels.map(|c| c.distinct)),
        ];
        let width = ui.available_width();
        let digits = rows
            .iter()
            .flat_map(|(_, row)| row)
            .max()
            .unwrap()
            .to_string()
            .len();
        let column = (width - 51.0) / 3.0;
        // Use a channel switcher instead of rounding or clipping large counts.
        let compact = column < digits as f32 * 7.0 + 5.0;
        let labels = ["R", "G", "B"];
        let id = ui.make_persistent_id("measurement-channel");
        let mut selected = ui
            .ctx()
            .data(|data| data.get_temp::<usize>(id))
            .unwrap_or(0);
        if compact {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                let button_width = ((width - 6.0) / 3.0).floor();
                for (i, label) in labels.iter().enumerate() {
                    if ui
                        .add_sized(
                            vec2(button_width, 22.0),
                            egui::Button::selectable(
                                selected == i,
                                RichText::new(*label).strong().color(colors[i]),
                            ),
                        )
                        .clicked()
                    {
                        selected = i;
                        ui.ctx().data_mut(|data| data.insert_temp(id, i));
                    }
                }
            });
        }
        let header = if compact { 0.0 } else { 18.0 };
        let (response, painter) = ui.allocate_painter(
            vec2(width, header + rows.len() as f32 * 19.0),
            egui::Sense::hover(),
        );
        let rect = response.rect;
        let right = |i| {
            rect.right()
                - 3.0
                - if compact {
                    0.0
                } else {
                    (2 - i) as f32 * column
                }
        };
        if !compact {
            for (i, label) in labels.iter().enumerate() {
                painter.text(
                    pos2(right(i), rect.top() + header * 0.5),
                    Align2::RIGHT_CENTER,
                    label,
                    FontId::monospace(12.0),
                    colors[i],
                );
            }
        }
        for (index, (label, values)) in rows.into_iter().enumerate() {
            let top = rect.top() + header + index as f32 * 19.0;
            let y = top + 9.5;
            let row = Rect::from_min_size(pos2(rect.left(), top), vec2(width, 19.0));
            if index % 2 == 0 {
                painter.rect_filled(row, 3.0, palette.canvas);
            }
            painter.text(
                pos2(rect.left() + 3.0, y),
                Align2::LEFT_CENTER,
                label,
                FontId::proportional(11.0),
                palette.muted,
            );
            for (i, value) in values.iter().enumerate() {
                if !compact || selected == i {
                    painter.text(
                        pos2(right(i), y),
                        Align2::RIGHT_CENTER,
                        value.to_string(),
                        FontId::monospace(11.0),
                        palette.ink,
                    );
                }
            }
        }
        ui.small("P50 is the median. Endpoint counts show pixels at 0 and 65535.");
        ui.small("Distinct shows how many 16-bit codes occur. Effective bit depth also depends on noise.");
    }
}

struct Workspace {
    frame: Arc<RawFrame>,
    repair: retouch::Panel,
    shading: Option<ShadingCalibration>,
    folder: Option<PathBuf>,
    folder_settings: folder::FolderSettings,
    files: Vec<PathBuf>,
    loose_files: Vec<PathBuf>,
    source: FrameSource,
    operation: Option<Receiver<io::Result<Operation>>>,
    dialog: DialogState,
    series: Option<Arc<series::Control>>,
    series_setup: Option<series::Setup>,
    capture_infrared: bool,
    texture: TextureHandle,
    histogram: Histogram,
    proof: FilmProof,
    candidates: Vec<ScannerCandidate>,
    scanner: Option<ScannerSelection>,
    connecting: Option<String>,
    inventory_loaded: bool,
    picking_device: bool,
    mode: Mode,
    preferences: settings::Preferences,
    // The displayed frame can belong to a different scanner or an earlier load.
    frame_carrier: Option<Carrier>,
    saved_recipe: Option<silvercraft::recipes::Recipe>,
    invert_preview: bool,
    actual_size: bool,
    density: density::Tool,
    frame_editor: Option<frame_editor::Dialog>,
    analog_date: Option<String>,
    focus_input: u8,
    reported_focus: Option<u8>,
    status: String,
}

struct SilverCraft {
    tabs: Vec<Workspace>,
    active: usize,
    settings: settings::Settings,
    packages: packages::Packages,
    icon: TextureHandle,
    link_sender: Sender<(&'static str, io::Result<()>)>,
    link_receiver: Receiver<(&'static str, io::Result<()>)>,
    link_error: Option<String>,
}

impl SilverCraft {
    fn new(
        ctx: &egui::Context,
        paths: Vec<PathBuf>,
        folder: Option<PathBuf>,
        install_on_exit: Arc<Mutex<Option<app_update::StagedUpdate>>>,
    ) -> Self {
        let settings = settings::Settings::load(ctx);
        let mut tab = Workspace::new(ctx, settings.preferences());
        if let Some(folder) = folder {
            tab.set_project(ctx, folder);
        } else if !paths.is_empty() {
            tab.open_loose_files(ctx, paths);
        } else {
            tab.refresh_scanners(ctx);
        }
        let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"))
            .unwrap_or_default();
        let icon = ctx.load_texture(
            "silvercraft-icon",
            egui::ColorImage::from_rgba_unmultiplied(
                [icon.width as usize, icon.height as usize],
                &icon.rgba,
            ),
            egui::TextureOptions::LINEAR,
        );
        let (link_sender, link_receiver) = mpsc::channel();
        let packages = packages::Packages::new(
            ctx,
            settings.preferences().check_app_updates,
            install_on_exit,
        );
        Self {
            tabs: vec![tab],
            active: 0,
            settings,
            packages,
            icon,
            link_sender,
            link_receiver,
            link_error: None,
        }
    }

    fn new_tab(&mut self, ctx: &egui::Context) {
        self.tabs
            .push(Workspace::new(ctx, self.settings.preferences()));
        self.active = self.tabs.len() - 1;
        self.tabs[self.active].refresh_scanners(ctx);
    }

    fn refresh_active_project(&mut self) {
        // Another tab can use the same disconnected volume. Avoid listing it
        // synchronously during a pending folder check, even on a tab switch.
        if self.tabs.iter().all(|tab| tab.dialog == DialogState::Idle) {
            self.tabs[self.active].refresh_project();
        }
    }

    fn close_tab(&mut self, ctx: &egui::Context) {
        if self.tabs[self.active].operation.is_some() {
            return;
        }
        self.tabs.remove(self.active);
        if self.tabs.is_empty() {
            self.new_tab(ctx);
        } else {
            self.active = self.active.min(self.tabs.len() - 1);
            self.refresh_active_project();
        }
    }
}

impl Workspace {
    fn new(ctx: &egui::Context, preferences: settings::Preferences) -> Self {
        let frame = RawFrame::new(1, 1, vec![0; 3]).expect("one RGB pixel");
        let (texture, histogram, proof) = Self::texture(ctx, &frame, false, None);
        Self {
            folder: None,
            folder_settings: folder::FolderSettings::default(),
            files: Vec::new(),
            loose_files: Vec::new(),
            source: FrameSource::Empty,
            operation: None,
            dialog: DialogState::Idle,
            series: None,
            series_setup: None,
            capture_infrared: false,
            frame: Arc::new(frame),
            repair: retouch::Panel::default(),
            shading: None,
            texture,
            histogram,
            proof,
            candidates: Vec::new(),
            scanner: None,
            connecting: None,
            inventory_loaded: false,
            picking_device: true,
            mode: Mode::PositionFocus,
            preferences,
            frame_carrier: None,
            saved_recipe: None,
            invert_preview: preferences.positive_preview,
            actual_size: preferences.actual_pixels,
            density: density::Tool::default(),
            frame_editor: None,
            analog_date: None,
            focus_input: 1,
            reported_focus: None,
            status: String::new(),
        }
    }

    fn texture(
        ctx: &egui::Context,
        frame: &RawFrame,
        invert: bool,
        shading: Option<&ShadingCalibration>,
    ) -> (TextureHandle, Histogram, FilmProof) {
        Self::prepare_preview(frame, invert, shading, Self::preview_step(ctx, frame)).upload(ctx)
    }

    fn prepare_preview(
        frame: &RawFrame,
        invert: bool,
        shading: Option<&ShadingCalibration>,
        step: usize,
    ) -> capture_preview::Preview {
        let histogram = Histogram::measure(frame, shading);
        Self::render_preview(frame, invert, shading, step, histogram)
    }

    fn render_preview(
        frame: &RawFrame,
        invert: bool,
        shading: Option<&ShadingCalibration>,
        step: usize,
        histogram: Histogram,
    ) -> capture_preview::Preview {
        let (w, h) = (frame.width() as usize, frame.height() as usize);
        let shading = shading.filter(|calibration| invert && calibration.columns().len() == w);
        let proof = FilmProof::new(invert, histogram.proof_limits);
        let mut pixels = Vec::with_capacity(w.div_ceil(step) * h.div_ceil(step));
        for row in frame.samples().chunks_exact(w * 3).step_by(step) {
            for (x, &pixel) in row.as_chunks::<3>().0.iter().enumerate().step_by(step) {
                pixels.push(proof.color(x, pixel, shading));
            }
        }
        let image = egui::ColorImage::new([w.div_ceil(step), h.div_ceil(step)], pixels);
        capture_preview::Preview {
            image,
            histogram,
            proof,
        }
    }

    fn set_project(&mut self, ctx: &egui::Context, folder: PathBuf) {
        match folder
            .canonicalize()
            .and_then(|folder| project_frames(&folder).map(|files| (folder, files)))
        {
            Ok((folder, files)) => {
                self.status = format!("{} folder frames", files.len());
                let saved_settings = folder::FolderSettings::read(&folder);
                if self
                    .folder
                    .as_ref()
                    .is_some_and(|current| current != &folder)
                {
                    self.folder_settings.resolution_ppi = None;
                    self.folder_settings.scan_area = None;
                    self.folder_settings.slide_exposure_percent = None;
                }
                self.folder = Some(folder);
                self.files = files;
                if self.picking_device {
                    self.picking_device = false;
                    self.mode = Mode::Inspect;
                }
                if let Some(path) = self.files.first().cloned() {
                    self.open_file(ctx, path);
                } else if matches!(self.source, FrameSource::File(_)) {
                    self.source = FrameSource::Empty;
                    self.saved_recipe = None;
                    self.frame_carrier = None;
                    self.repair = retouch::Panel::default();
                    self.analog_date = None;
                    self.density.clear_sample();
                }
                match saved_settings {
                    Ok(Some(settings)) => {
                        self.focus_input = settings.manual_focus.unwrap_or(1);
                        self.folder_settings = settings;
                        self.status.push_str(" · Folder settings loaded");
                    }
                    Ok(None) => {}
                    Err(error) => {
                        self.status = format!("Could not load {}: {error}", folder::FILE_NAME)
                    }
                }
            }
            Err(error) => self.status = format!("Could not open {}: {error}", folder.display()),
        }
    }

    fn refresh_project(&mut self) {
        // Returning to a tab must not synchronously probe the same potentially
        // disconnected folder its chooser is about to replace.
        if self.dialog != DialogState::Idle {
            return;
        }
        if let Some(folder) = &self.folder {
            match project_frames(folder) {
                Ok(files) => self.files = files,
                Err(error) => self.status = format!("Could not list project frames: {error}"),
            }
        }
    }

    fn with_dialog_directory(
        &mut self,
        ctx: &egui::Context,
        hint: Option<PathBuf>,
        show: impl FnOnce(&mut Self, &egui::Context, Option<&Path>) + Send + 'static,
    ) {
        if self.operation.is_some() {
            return;
        }
        let Some(hint) = hint else {
            show(self, ctx, None);
            return;
        };
        // Only the background operation waits for the probe. Return the
        // native dialog to the UI thread, preserving the status on cancel.
        let status = self.status.clone();
        self.dialog = DialogState::Checking;
        self.start_operation(ctx, &status, move || {
            let folder = dialog_directory(Some(&hint)).map(Path::to_owned);
            Ok(Operation::ShowDialog(folder, Box::new(show)))
        });
    }

    fn choose_project(&mut self, ctx: &egui::Context) {
        self.with_dialog_directory(ctx, self.folder.clone(), |tab, ctx, directory| {
            let mut dialog = rfd::FileDialog::new().set_title("Choose a scan folder");
            if let Some(folder) = directory {
                dialog = dialog.set_directory(folder);
            }
            if let Some(folder) = dialog.pick_folder() {
                tab.set_project(ctx, folder);
            }
        });
    }

    fn open_loose_files(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        if let Some(first) = paths.first().cloned() {
            self.loose_files = paths;
            self.picking_device = false;
            self.mode = Mode::Inspect;
            self.open_file(ctx, first);
        }
    }

    fn invalidate_preview(&mut self) {
        if matches!(self.source, FrameSource::Preview) {
            self.source = FrameSource::Empty;
            self.saved_recipe = None;
            self.frame_carrier = None;
            self.density.clear_sample();
            self.repair = retouch::Panel::default();
        }
    }

    fn selected_path(&self) -> Option<&Path> {
        match &self.source {
            FrameSource::File(path) => Some(path),
            _ => None,
        }
    }

    fn active_frame_name(&self) -> &str {
        match &self.source {
            FrameSource::File(path) => display_name(path),
            _ => self.source_label(),
        }
    }

    fn source_label(&self) -> &'static str {
        match self.source {
            FrameSource::File(_) if self.histogram.synthetic => "Synthetic TIFF",
            FrameSource::File(_) => match self.frame_carrier {
                Some(Carrier::EpsonReflective) => "Epson paper · TIFF",
                Some(Carrier::EpsonHolder) => "Epson dry holder · TIFF",
                Some(Carrier::MountedSlide) => "Mounted slide · TIFF",
                _ => "TIFF file",
            },
            FrameSource::Preview => match self.frame_carrier {
                Some(Carrier::EpsonReflective) => "Epson paper preview",
                Some(Carrier::EpsonHolder) => "Epson holder preview",
                Some(Carrier::MountedSlide) => "Mounted slide preview",
                _ => "Reduced preview",
            },
            FrameSource::Replay => "Synthetic replay",
            FrameSource::Empty => "No frame",
        }
    }

    fn step_frame(&mut self, ctx: &egui::Context, forward: bool) {
        let paths = if self.folder.is_some() {
            &self.files
        } else {
            &self.loose_files
        };
        let current = self
            .selected_path()
            .and_then(|path| paths.iter().position(|file| file == path));
        if let Some(index) = frame_index(paths.len(), current, forward)
            && current != Some(index)
        {
            self.open_file(ctx, paths[index].clone());
        }
    }

    fn start_operation(
        &mut self,
        ctx: &egui::Context,
        status: &str,
        work: impl FnOnce() -> io::Result<Operation> + Send + 'static,
    ) {
        if self.operation.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.operation = Some(rx);
        self.status = status.to_owned();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(work());
            ctx.request_repaint();
        });
    }

    fn poll_tab(&mut self, ctx: &egui::Context, visible: bool) {
        // Keep the result in its originating tab's channel until the user
        // returns. Background scans and saves must still deliver their results.
        if !visible && self.dialog != DialogState::Idle {
            self.dialog = DialogState::Deferred;
            return;
        }
        self.poll_operation(ctx);
    }

    fn poll_operation(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.operation else { return };
        let result = match rx.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(io::Error::other("Scanner worker stopped.")),
            Ok(result) => result,
        };
        self.operation = None;
        let dialog = std::mem::replace(&mut self.dialog, DialogState::Idle);
        match result {
            Ok(Operation::ShowDialog(folder, show)) => {
                // A volume can disappear while this tab is hidden. Drop the
                // stale hint for all choosers without blocking the UI again.
                let hint = if dialog == DialogState::Checking {
                    folder.as_deref()
                } else {
                    None
                };
                show(self, ctx, hint);
            }
            Ok(Operation::RepairReady(result)) => {
                self.apply_repair(ctx, *result);
            }
            Ok(Operation::Paired(path)) => {
                self.refresh_project();
                if self.folder.is_none() && !self.loose_files.contains(&path) {
                    self.loose_files.push(path.clone());
                }
                self.open_file(ctx, path);
                self.mode = Mode::Repair;
            }
            Ok(Operation::RepairedCopy(path)) => {
                self.refresh_project();
                self.status = format!("Verified repaired RGB16 copy · {}", display_name(&path));
            }
            Ok(Operation::Saved { path, focus }) => {
                self.status = format!("Saved {}", display_name(&path));
                self.reported_focus = focus.as_ref().and_then(|report| report.after_scan);
                if let Some(focus) = focus {
                    if focus.matched_before_and_after {
                        self.status.push_str(&format!(
                            " · Focus {} verified before and after exposure",
                            focus.before_scan
                        ));
                    } else {
                        let after = focus
                            .after_scan
                            .map_or_else(|| "unverified".into(), |value| value.to_string());
                        self.status.push_str(&format!(
                            " · Focus requested {}, before exposure {}, after exposure {after}",
                            focus.requested, focus.before_scan
                        ));
                    }
                    if let Some(warning) = focus.warning {
                        self.status.push_str(&format!(" · {warning}"));
                    }
                }
                self.load_capture(ctx, path);
            }
            Ok(Operation::CaptureReady(ready)) => self.install_capture(ctx, *ready),
            Ok(Operation::SeriesFinished(outcome)) => {
                let Some(control) = self.series.take() else {
                    return;
                };
                self.reported_focus = None;
                let saved = series::progress(&control);
                self.status = match outcome.stop {
                    None => format!("Series complete · {saved}"),
                    Some(series::Stop::Cancelled) => format!("Series stopped · {saved}"),
                    Some(series::Stop::Failed(error)) => {
                        format!("Series stopped · {saved}. {error}")
                    }
                };
                if let Some((path, number)) = outcome.last_saved {
                    self.folder_settings.next_number = number.saturating_add(1);
                    self.load_capture(ctx, path);
                }
            }
            Ok(Operation::DngExported {
                path,
                infrared_in_source,
            }) => {
                self.status = format!("Saved {}", path.display());
                if infrared_in_source {
                    self.status
                        .push_str(" · Infrared remains in the source TIFF");
                }
            }
            Ok(Operation::Moved(step)) => {
                self.reported_focus = None;
                self.status = if step.expected_index_reported {
                    format!(
                        "{:?} frame · device index {} → {}.",
                        step.direction, step.status_before[2], step.status_after[2]
                    )
                } else {
                    "Movement requested. The device did not confirm a frame step. Inspect the film gate.".into()
                };
            }
            Ok(Operation::Nudged(step)) => {
                self.reported_focus = Some(step.status_after[3]);
                self.status = format!(
                    "Fine {:?} movement acknowledged · {:.3} mm nominal · inspect the film gate",
                    step.direction,
                    f64::from(step.steps) * step.nominal_step_mm
                );
            }
            Ok(Operation::Focus { report, requested }) => {
                self.reported_focus = Some(report.current);
                self.focus_input = report.current.clamp(1, 30);
                if requested == Some(report.current) {
                    self.folder_settings.manual_focus = requested;
                }
                self.status = format!(
                    "Device reports focus {} · strip index {}",
                    report.current, report.relative_index
                );
            }
            Ok(Operation::Preview { frame, carrier }) => {
                self.frame = Arc::new(frame);
                self.repair = retouch::Panel::default();
                self.source = FrameSource::Preview;
                self.saved_recipe = None;
                self.frame_carrier = Some(carrier);
                self.invert_preview = self.preferences.invert_frame(self.frame_carrier);
                self.shading = None;
                self.density.clear_sample();
                self.analog_date = None;
                self.status = format!(
                    "{} · {} × {} px",
                    self.source_label(),
                    self.frame.width(),
                    self.frame.height()
                );
                self.sync_preview(ctx);
            }
            Ok(Operation::Edited {
                count,
                selected,
                error,
            }) => {
                self.refresh_project();
                if let Some(selected) = selected {
                    self.open_file(ctx, selected);
                }
                self.status = error.map_or_else(
                    || format!("Updated {count} frame(s)"),
                    |error| format!("Updated {count} frame(s). Stopped: {error}"),
                );
            }
            Ok(Operation::Inventory(candidates)) => {
                self.inventory_loaded = true;
                self.candidates = candidates;
                self.status.clear();
            }
            Ok(Operation::Connected(scanner)) => {
                let scanner = *scanner;
                self.invalidate_preview();
                let refreshed = self.connecting.is_none();
                if self.scanner.as_ref().is_some_and(|old| {
                    old.family != scanner.family
                        || old.is_mounted_slide() != scanner.is_mounted_slide()
                        || (old.carrier == Carrier::EpsonReflective)
                            != (scanner.carrier == Carrier::EpsonReflective)
                }) {
                    self.folder_settings.scan_area = None;
                    self.folder_settings.resolution_ppi = None;
                }
                self.connecting = None;
                self.picking_device = false;
                if !refreshed {
                    self.mode = Mode::PositionFocus;
                }
                self.reported_focus = None;
                self.series_setup = None;
                if !refreshed || !scanner.supports_infrared() {
                    self.capture_infrared = false;
                }
                self.status = format!(
                    "Connected · {} · Firmware {} · Driver v{}",
                    scanner.model, scanner.firmware, scanner.driver_version
                );
                self.scanner = Some(scanner);
            }
            Err(error) => {
                self.series = None;
                self.connecting = None;
                self.reported_focus = None;
                self.status = error.to_string();
            }
        }
    }

    fn scan_focus_label(&self) -> String {
        if self.capture_infrared {
            return "Infrared · Focus 1".into();
        }
        self.folder_settings.manual_focus.map_or_else(
            || "Profile focus 1".into(),
            |value| format!("Manual focus {value}"),
        )
    }

    fn open_dialog(&mut self, ctx: &egui::Context) {
        if self.operation.is_some() {
            return;
        }
        if let Some(paths) = rfd::FileDialog::new()
            .add_filter("16-bit RGB TIFF", &["tif", "tiff"])
            .pick_files()
        {
            self.open_loose_files(ctx, paths);
        }
    }

    fn load_replay(&mut self, ctx: &egui::Context) {
        if self.operation.is_some() {
            return;
        }
        self.source = FrameSource::Replay;
        self.saved_recipe = None;
        self.frame_carrier = None;
        self.analog_date = None;
        self.picking_device = false;
        self.mode = Mode::Inspect;
        self.density.clear_sample();
        self.frame = Arc::new(replay_frame());
        self.repair = retouch::Panel::default();
        self.shading = None;
        self.invert_preview = false;
        self.sync_preview(ctx);
        self.status = "Synthetic replay loaded".into();
    }

    fn proof_label(&self) -> &'static str {
        if positive_original(self.frame_carrier) {
            "Inverted proof"
        } else {
            "Positive proof"
        }
    }

    fn native_label(&self) -> &'static str {
        if self.frame_carrier == Some(Carrier::EpsonReflective) {
            "Reflective"
        } else {
            "Transmission"
        }
    }

    fn display_label(&self) -> &'static str {
        if self.invert_preview {
            self.proof_label()
        } else {
            self.native_label()
        }
    }

    fn apply_preferences(&mut self, ctx: &egui::Context, prefs: settings::Preferences) {
        // A theme or scale change must not reset a tab's proof or magnification.
        if self.preferences.actual_pixels != prefs.actual_pixels {
            self.actual_size = prefs.actual_pixels;
        }
        if !positive_original(self.frame_carrier)
            && self.preferences.positive_preview != prefs.positive_preview
        {
            self.invert_preview = prefs.positive_preview;
            self.sync_preview(ctx);
        }
        self.preferences = prefs;
    }

    fn sync_preview(&mut self, ctx: &egui::Context) {
        // File loads install their own measured source. A proof toggle on a
        // large scan only needs to regenerate the bounded display texture.
        let histogram = if matches!(self.source, FrameSource::File(_)) {
            self.histogram.clone()
        } else {
            Histogram::measure(&self.frame, self.shading.as_ref())
        };
        (self.texture, self.histogram, self.proof) = Self::render_preview(
            &self.frame,
            self.invert_preview,
            self.shading.as_ref(),
            Self::preview_step(ctx, &self.frame),
            histogram,
        )
        .upload(ctx);
        self.repair.invalidate_tiles();
    }

    fn choose_scanner(&mut self, ctx: &egui::Context) {
        if self.operation.is_none() {
            self.picking_device = true;
            self.candidates.clear();
            self.inventory_loaded = false;
            self.refresh_scanners(ctx);
        }
    }

    fn refresh_scanners(&mut self, ctx: &egui::Context) {
        self.start_operation(ctx, "Finding USB scanners…", || {
            scanner_candidates().map(Operation::Inventory)
        });
    }

    fn scan_options(&self) -> ScanOptions {
        let resolutions = self
            .scanner
            .as_ref()
            .map(ScannerSelection::capture_resolutions)
            .unwrap_or(&[1250]);
        ScanOptions {
            infrared: self.capture_infrared,
            resolution_ppi: self
                .folder_settings
                .resolution_ppi
                .filter(|value| resolutions.contains(value))
                .unwrap_or_else(|| {
                    if self.scanner.as_ref().is_some_and(|s| s.is_mounted_slide())
                        && self.folder_settings.slide_exposure_percent == Some(125)
                    {
                        1250
                    } else {
                        self.scanner
                            .as_ref()
                            .map_or(1250, ScannerSelection::standard_ppi)
                    }
                }),
            area: if self.capture_infrared {
                None
            } else {
                self.folder_settings.scan_area
            },
            slide_exposure_percent: self
                .scanner
                .as_ref()
                .filter(|s| s.is_mounted_slide())
                .and(self.folder_settings.slide_exposure_percent),
        }
    }

    fn start_scan(&mut self, ctx: &egui::Context) {
        if !self.can_capture() {
            return;
        }
        let (Some(scanner), Some(folder)) = (self.scanner.clone(), &self.folder) else {
            return;
        };
        let (reservation, number) = match naming::CapturePath::reserve(
            folder,
            &self.folder_settings.filename_prefix,
            self.folder_settings.next_number,
        ) {
            Ok(value) => value,
            Err(error) => {
                self.status = error.to_string();
                return;
            }
        };
        self.folder_settings.next_number = number.saturating_add(1);
        let focus = self.capture_focus();
        let options = self.scan_options();
        let channels = if options.infrared { "RGB + IR" } else { "RGB" };
        let mut message = format!("Scanning {channels} at {} ppi…", options.resolution_ppi);
        if self.strip_scanner().is_some() {
            message.push_str(" After a restart the film gate may take over a minute to settle.");
        } else if scanner.is_mounted_slide() {
            message = format!("Scanning mounted slide at {} ppi…", options.resolution_ppi);
        } else if scanner.carrier == Carrier::EpsonReflective {
            message = format!("Scanning paper at {} ppi…", options.resolution_ppi);
        }
        self.start_operation(ctx, &message, move || {
            let report = scanner.scan_with_options(&reservation.0, focus, options)?;
            Ok(Operation::Saved {
                path: reservation.0.clone(),
                focus: report.focus,
            })
        });
    }

    fn can_capture(&self) -> bool {
        self.operation.is_none()
            && self
                .scanner
                .as_ref()
                .is_some_and(|s| s.capabilities.capture && !s.is_empty_gate())
    }

    fn can_start_series(&self) -> bool {
        self.can_capture()
            && self.folder.is_some()
            && self
                .strip_scanner()
                .is_some_and(ScannerSelection::supports_series)
    }

    fn strip_scanner(&self) -> Option<&ScannerSelection> {
        self.scanner
            .as_ref()
            .filter(|scanner| scanner.carrier == Carrier::FilmStrip)
    }

    fn capture_focus(&self) -> Option<u8> {
        if self.capture_infrared {
            return Some(1);
        }
        // A saved strip focus remains available when the operator reloads a strip.
        self.strip_scanner()
            .filter(|s| s.capabilities.manual_focus)
            .and(self.folder_settings.manual_focus)
    }

    fn start_preview(&mut self, ctx: &egui::Context) {
        if !self.can_capture() {
            return;
        }
        let Some(scanner) = self.scanner.clone() else {
            return;
        };
        let focus = self.capture_focus();
        let carrier = scanner.carrier;
        let options = self.scan_options();
        let message = match carrier {
            Carrier::FilmStrip => {
                "Acquiring a preview… After a restart the film gate may take over a minute to settle."
            }
            Carrier::MountedSlide => "Acquiring a mounted slide preview…",
            Carrier::EpsonReflective => "Acquiring a reflective paper preview…",
            Carrier::EpsonHolder => "Acquiring an Epson holder preview…",
            _ => "Acquiring a reduced preview…",
        };
        self.start_operation(ctx, message, move || {
            scanner
                .preview_for_scan(focus, options)
                .map(|frame| Operation::Preview { frame, carrier })
        });
    }

    fn position_and_focus(&mut self, ui: &mut Ui) {
        let Some(scanner) = self.strip_scanner() else {
            return;
        };
        let idle = self.operation.is_none();
        let whole = idle && scanner.capabilities.frame_transport;
        let fine = idle && scanner.capabilities.fine_transport;
        let focus = idle && scanner.capabilities.manual_focus;
        ribbon::group(ui, "Whole frame", 159.0, |ui| {
            for (label, icon, direction) in [
                ("Previous", Icon::Previous, FilmDirection::Previous),
                ("Next frame", Icon::Next, FilmDirection::Next),
            ] {
                if ribbon::action(ui, icon, label, whole, false).clicked()
                    && let Some(scanner) = self.scanner.clone()
                {
                    self.invalidate_preview();
                    self.start_operation(ui.ctx(), "Moving the film…", move || {
                        scanner.move_film(direction).map(Operation::Moved)
                    });
                }
            }
        });
        ui.separator();
        ribbon::group(ui, "Fine position", 239.0, |ui| {
            ui.add_enabled_ui(fine, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(67.0);
                    ui.label(
                        RichText::new("Steps")
                            .size(10.5)
                            .color(theme::palette(ui).muted),
                    );
                    ui.add_sized(
                        vec2(62.0, 25.0),
                        egui::DragValue::new(&mut self.folder_settings.fine_position_steps)
                            .range(1..=MAX_NUDGE_STEPS),
                    )
                    .on_hover_text("Motor steps per request");
                    ui.small(format!(
                        "{:.3} mm",
                        f64::from(self.folder_settings.fine_position_steps) * NOMINAL_STEP_MM
                    ))
                    .on_hover_text("Nominal travel. Check clearance at the loaded strip’s ends.");
                });
            });
            for (label, icon, direction) in [
                ("Nudge back", Icon::NudgeBack, FilmDirection::Previous),
                ("Nudge forward", Icon::NudgeForward, FilmDirection::Next),
            ] {
                if ribbon::action(ui, icon, label, fine, false).clicked()
                    && let Some(scanner) = self.scanner.clone()
                {
                    let steps = self.folder_settings.fine_position_steps;
                    self.invalidate_preview();
                    self.start_operation(ui.ctx(), "Fine-positioning the film…", move || {
                        scanner.nudge(direction, steps).map(Operation::Nudged)
                    });
                }
            }
        });
        ui.separator();
        ribbon::group(ui, "Focus", 318.0, |ui| {
            if ribbon::action(ui, Icon::Refresh, "Read focus", focus, false).clicked()
                && let Some(scanner) = self.scanner.clone()
            {
                self.start_operation(ui.ctx(), "Reading focus…", move || {
                    scanner.focus(None).map(|report| Operation::Focus {
                        report,
                        requested: None,
                    })
                });
            }
            if self.capture_infrared {
                ui.vertical(|ui| {
                    ui.strong("Infrared · Focus 1");
                    ui.small("Clear Include infrared to set focus.");
                });
                return;
            }
            ui.add_enabled_ui(focus, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(60.0);
                    ui.label(
                        RichText::new("Manual")
                            .size(10.5)
                            .color(theme::palette(ui).muted),
                    );
                    ui.add_sized(
                        vec2(54.0, 25.0),
                        egui::DragValue::new(&mut self.focus_input).range(1..=30),
                    )
                    .on_hover_text("Manual focus position from 1 to 30");
                });
            });
            if ribbon::action(ui, Icon::Focus, "Set focus", focus, false)
                .on_hover_text("Apply the value and use it for the next scan")
                .clicked()
                && let Some(scanner) = self.scanner.clone()
            {
                let requested = Some(self.focus_input);
                self.invalidate_preview();
                self.start_operation(ui.ctx(), "Setting manual focus…", move || {
                    scanner
                        .focus(requested)
                        .map(|report| Operation::Focus { report, requested })
                });
            }
            if ribbon::action(
                ui,
                Icon::Focus,
                "Profile focus",
                idle && self.folder_settings.manual_focus.is_some(),
                self.folder_settings.manual_focus.is_none(),
            )
            .on_hover_text("Use profile focus 1 when scanning")
            .clicked()
            {
                self.folder_settings.manual_focus = None;
                self.status = "Next scan will use profile focus 1".into();
            }
        });
    }

    fn export(&mut self) {
        if !matches!(self.source, FrameSource::File(_) | FrameSource::Replay) {
            return;
        }
        let path = rfd::FileDialog::new()
            .set_title("Export uncorrected 16-bit TIFF")
            .add_filter("16-bit RGB TIFF", &["tif", "tiff"])
            .set_file_name(if self.selected_path().is_some() {
                "film-copy.tiff"
            } else {
                "synthetic-negative.tiff"
            })
            .save_file();
        if let Some(path) = path {
            let result = match self.selected_path() {
                Some(source) => silvercraft::copy_archive(source, &path),
                None => export_replay(&path).map(|_| ()),
            };
            self.status = match result {
                Ok(_) => format!("Saved {}", path.display()),
                Err(error) => format!("Export failed: {error}"),
            };
        }
    }

    fn export_dng(&mut self, ctx: &egui::Context) {
        if self.operation.is_some()
            || !matches!(self.source, FrameSource::File(_) | FrameSource::Replay)
        {
            return;
        }
        let source = self.selected_path().map(Path::to_owned);
        let name = source
            .as_deref()
            .and_then(Path::file_stem)
            .map(|name| name.to_string_lossy());
        let Some(mut path) = rfd::FileDialog::new()
            .set_title("Export Linear DNG")
            .add_filter("Linear DNG", &["dng"])
            .set_file_name(format!(
                "{}.dng",
                name.as_deref().unwrap_or("synthetic-negative")
            ))
            .save_file()
        else {
            return;
        };
        if path.extension().is_none() {
            path.set_extension("dng");
        }
        self.start_operation(ctx, "Writing and verifying Linear DNG…", move || {
            let report = match source {
                Some(input) => silvercraft::dng::export_tiff(&input, &path),
                None => silvercraft::dng::export_replay(&path),
            }?;
            Ok(Operation::DngExported {
                path,
                infrared_in_source: report.infrared_in_source,
            })
        });
    }
}

impl SilverCraft {
    fn launch_link(&mut self, ctx: &egui::Context, label: &'static str, url: &'static str) {
        self.link_error = None;
        let output = self.link_sender.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = output.send((label, open_external(url)));
            ctx.request_repaint();
        });
    }

    fn appbar(&mut self, ui: &mut Ui) {
        let left = if cfg!(target_os = "macos") {
            (84.0 / ui.ctx().zoom_factor()).round() as i8
        } else {
            12
        };
        egui::Panel::top("application")
            .frame(
                egui::Frame::NONE.fill(ribbon::CHROME).inner_margin(egui::Margin {
                    left,
                    right: 12, top: 4, bottom: 4,
                }),
            )
            .show(ui, |ui| {
                let drag = ui.interact(
                    ui.max_rect(), ui.make_persistent_id("title-drag"), egui::Sense::click_and_drag(),
                );
                if drag.double_clicked() {
                    let maximized = ui.ctx().input(|input| input.viewport().maximized.unwrap_or(false));
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                } else if drag.drag_started() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                ui.horizontal(|ui| {
                    let width = ui.available_width();
                    let compact = width < 604.0;
                    ui.spacing_mut().item_spacing.x = 5.0;
                    ui.visuals_mut().override_text_color = Some(ribbon::CHROME_TEXT);
                    ui.visuals_mut().widgets.hovered.weak_bg_fill = Color32::from_rgb(54, 59, 69);
                    if width >= 480.0 {
                        ui.label(
                            RichText::new("SilverCraft").strong().size(16.0).color(ribbon::CHROME_TEXT),
                        );
                        ui.add_space(8.0);
                        ui.separator();
                    }
                    let file = ui.scope(|ui| {
                        let widgets = &mut ui.visuals_mut().widgets;
                        let hover = Color32::from_rgb(54, 59, 69);
                        let pressed = Color32::from_rgb(65, 71, 82);
                        for (visuals, fill) in [
                            (&mut widgets.inactive, ribbon::CHROME),
                            (&mut widgets.hovered, hover),
                            (&mut widgets.active, pressed),
                            (&mut widgets.open, pressed),
                        ] {
                            visuals.bg_fill = fill;
                            visuals.weak_bg_fill = fill;
                            visuals.bg_stroke = Stroke::NONE;
                        }
                        let label = if self.packages.has_app_update() { "File •" } else { "File" };
                        ui.button(RichText::new(label).color(ribbon::CHROME_TEXT))
                    }).inner;
                    egui::Popup::menu(&file).show(|ui| {
                        ui.visuals_mut().override_text_color = Some(theme::palette(ui).ink);
                        if ui.button("New scanner tab").clicked() {
                            ui.close();
                            self.new_tab(ui.ctx());
                        }
                        if ui.add_enabled(self.tabs[self.active].operation.is_none(), egui::Button::new("Choose scanner…")).clicked() {
                            ui.close();
                            self.tabs[self.active].choose_scanner(ui.ctx());
                        }
                        if ui.button("Open Folder…").clicked() {
                            ui.close();
                            self.tabs[self.active].choose_project(ui.ctx());
                        }
                        if ui.button("Scanner drivers…").clicked() {
                            ui.close();
                            self.settings.open_drivers(&mut self.packages, None);
                        }
                        let update_label = if self.packages.has_app_update() { "Update available…" } else { "Search for Updates…" };
                        if ui.button(update_label).clicked() {
                            ui.close();
                            self.settings.open_updates(ui.ctx(), &mut self.packages);
                        }
                        if ui.button("Open TIFFs…").clicked() {
                            ui.close();
                            self.tabs[self.active].open_dialog(ui.ctx());
                        }
                        if ui.button("Save RGB16 TIFF…").clicked() {
                            ui.close();
                            self.tabs[self.active].export();
                        }
                        if ui.add_enabled(self.tabs[self.active].operation.is_none(), egui::Button::new("Synthetic replay")).clicked() {
                            ui.close();
                            self.tabs[self.active].load_replay(ui.ctx());
                        }
                        if compact {
                            ui.separator();
                            self.scanner_tabs(ui);
                        }
                    });
                    if !compact {
                        let room = (ui.available_width() - 310.0).max(0.0);
                        ui.allocate_ui_with_layout(
                            vec2(room, 28.0), egui::Layout::left_to_right(egui::Align::Center),
                            |ui| self.scanner_tabs(ui),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if width >= 390.0 {
                            ui.label(RichText::new(concat!("v", env!("CARGO_PKG_VERSION"))).size(12.0)
                                .color(Color32::from_rgb(186, 191, 202)));
                        }
                        if ribbon::icon_button(ui, Icon::Settings, "Settings", false).clicked() {
                            self.settings.open();
                        }
                        let update_available = self.packages.has_app_update();
                        if ui.add(
                            egui::Button::new(RichText::new("Updates").size(11.5).color(ribbon::CHROME_TEXT))
                                .fill(if update_available { Color32::from_rgb(135, 57, 14) } else { Color32::from_rgb(65, 50, 42) })
                                .selected(update_available)
                                .corner_radius(12)
                                .min_size(vec2(0.0, 25.0)),
                        ).on_hover_text(if update_available { "Update available" } else { "Check for SilverCraft updates" }).clicked() {
                            self.settings.open_updates(ui.ctx(), &mut self.packages);
                        }
                        for (label, url, tooltip) in [
                            ("New issue", "https://github.com/Maierhofer-Technology/SilverCraft/issues/new/choose", "Open the SilverCraft issue form in your browser"),
                            ("☕ Donate", "https://ko-fi.com/maierhofertechnology", "Open Maierhofer Technology’s Ko-fi page in your browser"),
                        ] {
                            let clicked = ui.add(
                                egui::Button::new(RichText::new(label).size(11.5))
                                    .fill(Color32::from_rgb(65, 50, 42))
                                    .corner_radius(12)
                                    .min_size(vec2(0.0, 25.0)),
                            ).on_hover_text(tooltip).clicked();
                            if clicked {
                                self.launch_link(ui.ctx(), label, url);
                            }
                        }
                    });
                });
            });
    }

    fn scanner_tabs(&mut self, ui: &mut Ui) {
        let mut picked = self.active;
        ui.horizontal(|ui| {
            let fill = Color32::from_rgb(51, 56, 67);
            if ui
                .add(egui::Button::new(RichText::new("+").color(ribbon::CHROME_TEXT)).fill(fill))
                .on_hover_text("New scanner tab (⌘T / Ctrl+T)")
                .clicked()
            {
                self.new_tab(ui.ctx());
                picked = self.active;
            }
            let close = ui.add_enabled(
                self.tabs.len() > 1 && self.tabs[self.active].operation.is_none(),
                egui::Button::new(RichText::new("×").color(ribbon::CHROME_TEXT)).fill(fill),
            );
            if close.on_hover_text("Close scanner tab").clicked() {
                self.close_tab(ui.ctx());
                picked = self.active;
            }
            egui::ScrollArea::horizontal()
                .id_salt("scanner-tabs")
                .show(ui, |ui| {
                    for (index, tab) in self.tabs.iter().enumerate() {
                        let label = if tab.picking_device {
                            "Choose scanner".to_owned()
                        } else if let Some(scanner) = &tab.scanner {
                            format!("{} · {}", scanner.family, scanner.location)
                        } else {
                            "Offline".to_owned()
                        };
                        let current = index == self.active;
                        if ui
                            .add(
                                egui::Button::selectable(
                                    current,
                                    RichText::new(&label).color(if current {
                                        ribbon::CHROME_TEXT
                                    } else {
                                        ui.visuals().text_color()
                                    }),
                                )
                                .fill(if current {
                                    fill
                                } else {
                                    Color32::TRANSPARENT
                                }),
                            )
                            .on_hover_text(label)
                            .clicked()
                        {
                            picked = index;
                        }
                    }
                });
        });
        if picked != self.active {
            self.active = picked;
            self.refresh_active_project();
        }
    }
}

impl Workspace {
    fn statusbar(&self, ui: &mut Ui, link_error: Option<&str>) {
        egui::Panel::bottom("status")
            .frame(
                egui::Frame::NONE
                    .fill(theme::palette(ui).surface)
                    .stroke(Stroke::new(1.0, theme::palette(ui).line))
                    .inner_margin(8),
            )
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.small(if self.operation.is_some() {
                        "Working"
                    } else {
                        "Idle"
                    });
                    ui.separator();
                    ui.small(
                        self.scanner
                            .as_ref()
                            .map_or("Offline", |scanner| scanner.model.as_str()),
                    );
                    if let Some(scanner) = &self.scanner {
                        if scanner.carrier == Carrier::EpsonReflective {
                            ui.small("· Reflective paper");
                        } else if let Some((title, _)) = gate_message(scanner.carrier) {
                            ui.small(format!("· {title}"));
                        }
                    }
                    ui.separator();
                    if !matches!(self.source, FrameSource::Empty) {
                        ui.small(format!(
                            "{} × {} px · RGB16",
                            self.frame.width(),
                            self.frame.height()
                        ));
                    }
                    if self.operation.is_some() {
                        ui.spinner();
                    }
                    if let Some(series) = &self.series {
                        ui.small(series::progress(series));
                        if ui
                            .add_enabled(!series.stop_requested(), egui::Button::new("Stop series"))
                            .clicked()
                        {
                            series.request_stop();
                        }
                        if series.stop_requested() {
                            ui.small("Stopping after the current operation…");
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.small("Maierhofer-Technology");
                    });
                });
                if let Some(error) = link_error {
                    ui.label(RichText::new(error).small().color(theme::palette(ui).muted));
                }
                if !self.status.is_empty() {
                    ui.label(
                        RichText::new(&self.status)
                            .small()
                            .color(theme::palette(ui).muted),
                    );
                }
            });
    }

    fn floating_ribbon(&mut self, ctx: &egui::Context, scene: Rect) -> f32 {
        let width = (scene.width() - 132.0).max(70.0);
        let compact = width < 440.0 || scene.height() < 380.0;
        let height = if self.mode == Mode::PositionFocus
            && self.strip_scanner().is_some()
            && width < 750.0
            && !compact
        {
            215.0
        } else {
            128.0
        };
        let mut picked = None;
        let response = egui::Area::new(egui::Id::new("floating-ribbon"))
            .fixed_pos(scene.min)
            .order(egui::Order::Foreground)
            .fade_in(false)
            .show(ctx, |ui| {
                if ui.is_sizing_pass() {
                    ctx.request_discard("Measure the floating ribbon before painting");
                }
                if scene.height() < 245.0 {
                    picked = ribbon::compact_bar(ui, self.mode, scene.width(), |ui| {
                        self.mode_actions(ui)
                    });
                    return;
                }
                ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
                ui.horizontal_top(|ui| {
                    picked = ribbon::switcher(ui, self.mode, height);
                    ribbon::floating_frame(ui).show(ui, |ui| {
                        ui.set_width(width);
                        ui.set_min_height(height - 18.0);
                        ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                        if compact {
                            egui::ScrollArea::horizontal()
                                .id_salt("compact-ribbon-actions")
                                .max_width(width)
                                .show(ui, |ui| {
                                    ui.horizontal_top(|ui| self.mode_actions(ui));
                                });
                        } else {
                            ui.horizontal_wrapped(|ui| self.mode_actions(ui));
                        }
                    });
                });
            })
            .response;
        if let Some(mode) = picked {
            self.mode = mode;
            ctx.request_repaint();
        }
        response.rect.bottom()
    }

    fn mode_actions(&mut self, ui: &mut Ui) {
        match self.mode {
            Mode::Capture => {
                let can_scan = self.can_capture() && self.folder.is_some();
                ribbon::group(ui, "Capture", 159.0, |ui| {
                    if ribbon::action(
                        ui,
                        Icon::Open,
                        "Set folder…",
                        self.operation.is_none(),
                        false,
                    )
                    .clicked()
                    {
                        self.choose_project(ui.ctx());
                    }
                    if ribbon::action(ui, Icon::Scan, "Scan frame", can_scan, false).clicked() {
                        self.start_scan(ui.ctx());
                    }
                });
                if self
                    .strip_scanner()
                    .is_some_and(ScannerSelection::supports_series)
                {
                    ui.separator();
                    ribbon::group(ui, "Film series", 82.0, |ui| {
                        if ribbon::action(ui, Icon::Scan, "Scan series…", self.can_start_series(), false)
                            .on_hover_text("Find the first image optically, check each frame and advance between verified saves")
                            .clicked()
                        {
                            let mut setup = series::Setup::for_folder(
                                &self.folder_settings.filename_prefix,
                                self.folder_settings.next_number,
                            );
                            setup.infrared = self.capture_infrared;
                            self.series_setup = Some(setup);
                        }
                    });
                }
            }
            Mode::PositionFocus => {
                let can_preview = self.can_capture();
                ribbon::group(ui, "Preview", 82.0, |ui| {
                    if ribbon::action(ui, Icon::Scan, "Preview scan", can_preview, false)
                        .on_hover_text("Acquire at the selected scanner's preview profile.")
                        .clicked()
                    {
                        self.start_preview(ui.ctx());
                    }
                });
                if self.strip_scanner().is_some() {
                    ui.separator();
                    self.position_and_focus(ui);
                }
            }
            Mode::Inspect => {
                ribbon::group(ui, "Magnification", 159.0, |ui| {
                    if ribbon::action(ui, Icon::Fit, "Fit frame", true, !self.actual_size).clicked()
                    {
                        self.actual_size = false;
                    }
                    if ribbon::action(ui, Icon::Actual, "Actual pixels", true, self.actual_size)
                        .clicked()
                    {
                        self.actual_size = true;
                    }
                });
                ui.separator();
                ribbon::group(ui, "Frame tools", 159.0, |ui| {
                    if ribbon::action(
                        ui,
                        Icon::Inspect,
                        "Density",
                        !matches!(self.source, FrameSource::Empty),
                        self.density.enabled,
                    )
                    .clicked()
                    {
                        self.density.enabled = !self.density.enabled;
                    }
                    let can_edit = self.operation.is_none()
                        && (self.selected_path().is_some() || !self.files.is_empty());
                    if ribbon::action(ui, Icon::Save, "Edit frames…", can_edit, false).clicked() {
                        self.open_frame_editor();
                    }
                });
                ui.separator();
                ribbon::group(ui, "Display", 159.0, |ui| {
                    let has_frame = !matches!(self.source, FrameSource::Empty);
                    if ribbon::action(
                        ui,
                        Icon::Scan,
                        if has_frame {
                            self.native_label()
                        } else {
                            "Original"
                        },
                        has_frame,
                        !self.invert_preview,
                    )
                    .clicked()
                    {
                        self.invert_preview = false;
                        self.sync_preview(ui.ctx());
                    }
                    if ribbon::action(
                        ui,
                        Icon::Proof,
                        self.proof_label(),
                        has_frame,
                        self.invert_preview,
                    )
                    .clicked()
                    {
                        self.invert_preview = true;
                        self.sync_preview(ui.ctx());
                    }
                });
            }
            Mode::Repair => self.repair_actions(ui),
            Mode::Export => ribbon::group(ui, "Output", 168.0, |ui| {
                let can_export = matches!(self.source, FrameSource::File(_) | FrameSource::Replay);
                if ribbon::action(ui, Icon::Save, "Save TIFF…", can_export, false).clicked() {
                    self.export();
                }
                if ribbon::action(
                    ui,
                    Icon::Save,
                    "Save DNG…",
                    can_export && self.operation.is_none(),
                    false,
                )
                .clicked()
                {
                    self.export_dng(ui.ctx());
                }
            }),
        }
    }

    fn sources(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.strong("Frames");
            if self.folder.is_some() && ui.small_button("Refresh").clicked() {
                self.refresh_project();
            }
        });
        if self.folder.is_none() && self.loose_files.is_empty() {
            ui.weak("Set a project folder in Capture to list its TIFFs.");
        } else if self.folder.is_some() && self.files.is_empty() {
            ui.weak("No SilverCraft .tiff files in this folder.");
        }
        let mut picked = None;
        for path in if self.folder.is_some() {
            &self.files
        } else {
            &self.loose_files
        } {
            if ui
                .selectable_label(self.selected_path() == Some(path), display_name(path))
                .clicked()
            {
                picked = Some(path.clone());
            }
        }
        if let Some(path) = picked
            && self.operation.is_none()
        {
            self.open_file(ui.ctx(), path);
        }
    }

    fn project_panel(&mut self, ui: &mut Ui) {
        self.recipe_panel(ui);
        if self.gate_notice(ui) {
            self.choose_scanner_button(ui);
            ui.separator();
        }
        section(ui, "Scan folder");
        if let Some(folder) = &self.folder {
            ui.label(folder.display().to_string());
        } else {
            ui.weak("Choose where this scanner will save its TIFFs.");
        }
        if ui
            .add_enabled(
                self.operation.is_none(),
                egui::Button::new("Choose folder…"),
            )
            .clicked()
        {
            self.choose_project(ui.ctx());
        }
        ui.separator();
        ui.strong("File names");
        ui.add_enabled_ui(self.series.is_none(), |ui| {
            ui.label("Prefix");
            ui.text_edit_singleline(&mut self.folder_settings.filename_prefix);
            ui.horizontal(|ui| {
                ui.label("Next number");
                ui.add(
                    egui::DragValue::new(&mut self.folder_settings.next_number).range(0..=u32::MAX),
                );
            });
        });
        match naming::filename(
            &self.folder_settings.filename_prefix,
            self.folder_settings.next_number,
        ) {
            Ok(name) => {
                ui.small(name);
            }
            Err(error) => {
                ui.colored_label(ui.visuals().error_fg_color, error.to_string());
            }
        }
        if self.scanner.is_some() && !self.capture_infrared {
            self.scan_geometry_panel(ui);
        }
        self.save_folder_button(ui);
    }

    fn scan_geometry_panel(&mut self, ui: &mut Ui) {
        ui.separator();
        ui.strong("Output crop");
        ui.add_enabled_ui(self.operation.is_none(), |ui| {
            let mut custom = self.folder_settings.scan_area.is_some();
            if ui
                .checkbox(&mut custom, "Custom scan area")
                .on_hover_text("Crop within the captured region with offsets from its top left.")
                .changed()
            {
                self.folder_settings.scan_area = custom.then_some(ScanArea {
                    x_um: 0,
                    y_um: 0,
                    width_um: 35_000,
                    height_um: 23_000,
                });
            }
            if let Some(area) = &mut self.folder_settings.scan_area {
                egui::Grid::new("capture-roi-fields").show(ui, |ui| {
                    for (label, value, minimum) in [
                        ("Left", &mut area.x_um, 0.0),
                        ("Top", &mut area.y_um, 0.0),
                        ("Width", &mut area.width_um, 0.001),
                        ("Height", &mut area.height_um, 0.001),
                    ] {
                        let mut millimeters = f64::from(*value) / 1000.0;
                        ui.label(label);
                        if ui
                            .add(
                                egui::DragValue::new(&mut millimeters)
                                    .range(minimum..=300.0)
                                    .speed(0.1)
                                    .suffix(" mm"),
                            )
                            .changed()
                        {
                            *value = (millimeters * 1000.0).round() as u32;
                        }
                        ui.end_row();
                    }
                });
            }
        });
    }

    fn save_folder_button(&mut self, ui: &mut Ui) {
        if let Some(folder) = &self.folder
            && ui
                .add_enabled(
                    self.operation.is_none(),
                    egui::Button::new("Save folder settings"),
                )
                .on_hover_text(
                    "Save the filename, sequence, and scanner controls to SilverCraft.toml",
                )
                .clicked()
        {
            self.status = match self.folder_settings.save(folder) {
                Ok(()) => format!("Saved {}", folder::FILE_NAME),
                Err(error) => format!("Could not save {}: {error}", folder::FILE_NAME),
            };
        }
    }

    fn open_frame_editor(&mut self) {
        self.frame_editor = Some(frame_editor::Dialog::new(
            self.selected_path().map(Path::to_owned),
            self.files.clone(),
            self.folder_settings.filename_prefix.clone(),
        ));
    }

    fn show_frame_editor(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.frame_editor else {
            return;
        };
        let (close, edits) = dialog.show(ctx);
        if close {
            self.frame_editor = None;
        }
        let Some(edits) = edits else {
            return;
        };
        let selected = self.selected_path().map(Path::to_owned);
        self.start_operation(ctx, "Updating TIFF metadata and names…", move || {
            let mut selected = selected;
            let mut count = 0;
            let mut error = None;
            for edit in edits {
                match silvercraft::metadata::edit_archive_frame(
                    &edit.source,
                    &edit.destination,
                    edit.date,
                ) {
                    Ok(()) => {
                        if selected.as_ref() == Some(&edit.source) {
                            selected = Some(edit.destination);
                        }
                        count += 1;
                    }
                    Err(cause) => {
                        error = Some(format!("{}: {cause}", display_name(&edit.source)));
                        break;
                    }
                }
            }
            Ok(Operation::Edited {
                count,
                selected,
                error,
            })
        });
    }

    fn refresh_film_button(&mut self, ui: &mut Ui) {
        if ui
            .add_enabled(
                self.operation.is_none(),
                egui::Button::new("Refresh film status"),
            )
            .on_hover_text("Check the film gate after changing media. This does not move the film.")
            .clicked()
            && let Some(scanner) = self.scanner.clone()
        {
            self.start_operation(ui.ctx(), "Checking film status…", move || {
                scanner
                    .refresh_film_status()
                    .map(Box::new)
                    .map(Operation::Connected)
            });
        }
    }

    fn gate_notice(&mut self, ui: &mut Ui) -> bool {
        let Some((title, message)) = self.scanner.as_ref().and_then(|s| gate_message(s.carrier))
        else {
            return false;
        };
        section(ui, title);
        ui.label(message);
        self.refresh_film_button(ui);
        true
    }

    fn position_panel(&mut self, ui: &mut Ui) {
        self.recipe_panel(ui);
        if self.strip_scanner().is_some() {
            section(ui, "Film gate");
            ui.label(format!(
                "{:.3} mm nominal travel",
                f64::from(self.folder_settings.fine_position_steps) * NOMINAL_STEP_MM
            ));
            ui.separator();
            ui.small("Next scan");
            ui.strong(self.scan_focus_label());
            if let Some(value) = self.reported_focus {
                ui.small(format!("Device reported focus {value}"));
            }
            self.refresh_film_button(ui);
        } else if !self.gate_notice(ui) {
            section(ui, "Preview");
            ui.weak(preview_hint(self.scanner.as_ref().map(|s| s.carrier)));
        }
        self.choose_scanner_button(ui);
        self.save_folder_button(ui);
    }

    fn choose_scanner_button(&mut self, ui: &mut Ui) {
        if ui
            .add_enabled(
                self.operation.is_none(),
                egui::Button::new("Choose scanner…"),
            )
            .on_hover_text("Select the scanner again after changing media or restarting it")
            .clicked()
        {
            self.choose_scanner(ui.ctx());
        }
    }

    fn export_panel(&self, ui: &mut Ui) {
        section(ui, "Output");
        ui.strong(self.active_frame_name());
        ui.label("RGB16 TIFF archive or Linear DNG editing copy");
        ui.small(
            "These exports use the original samples. Save a repaired copy in Dust & scratches.",
        );
        if self.frame.infrared_samples().is_some() {
            ui.small("The TIFF archive retains the infrared plane.");
        }
        ui.small(format!(
            "{} × {} px",
            self.frame.width(),
            self.frame.height()
        ));
    }

    fn inspector(&mut self, ui: &mut Ui) {
        if matches!(self.source, FrameSource::Empty) {
            ui.weak("Open a TIFF or scan a frame to inspect its samples.");
            return;
        }
        if self.density.enabled {
            self.density.show(ui);
            ui.separator();
        }
        section(ui, "Frame properties");
        if let Some(date) = &self.analog_date {
            ui.small("Estimated analog capture date");
            ui.label(date);
            ui.add_space(9.0);
        }
        for (name, value) in [
            ("Source", self.source_label().into()),
            (
                "Dimensions",
                format!("{} × {} px", self.frame.width(), self.frame.height()),
            ),
            (
                "Sample format",
                if self.frame.infrared_samples().is_some() {
                    "RGB + IR · 16-bit unsigned"
                } else {
                    "RGB · 16-bit unsigned"
                }
                .into(),
            ),
            ("Preview", self.display_label().into()),
        ] {
            ui.small(RichText::new(name).color(theme::palette(ui).muted));
            ui.label(value);
            ui.add_space(9.0);
        }
        if matches!(self.source, FrameSource::File(_)) {
            self.saved_capture_details(ui);
        }
        ui.separator();
        section(ui, "Sample histogram");
        let source = match self.source {
            FrameSource::Preview => "Preview samples",
            FrameSource::Replay => "Synthetic samples",
            FrameSource::File(_) if self.histogram.synthetic => "Synthetic TIFF samples",
            FrameSource::File(_) => "Original TIFF samples",
            FrameSource::Empty => return,
        };
        ui.small(format!(
            "{source} · {} pixels",
            self.histogram.measurements.pixels
        ));
        let (response, painter) =
            ui.allocate_painter(vec2(ui.available_width(), 64.0), egui::Sense::hover());
        let rect = response.rect;
        painter.rect_filled(rect, 3, theme::palette(ui).canvas);
        let peak = *self.histogram.bins.iter().flatten().max().unwrap_or(&1) as f32;
        let colors = if ui.visuals().dark_mode {
            [
                Color32::from_rgb(255, 131, 117),
                Color32::from_rgb(120, 209, 147),
                Color32::from_rgb(116, 167, 255),
            ]
        } else {
            [
                Color32::from_rgb(192, 75, 60),
                Color32::from_rgb(73, 134, 91),
                Color32::from_rgb(61, 104, 181),
            ]
        };
        for (bins, color) in self.histogram.bins.iter().zip(colors) {
            let points: Vec<_> = bins
                .iter()
                .enumerate()
                .map(|(i, count)| {
                    pos2(
                        rect.left() + i as f32 * rect.width() / 63.0,
                        rect.bottom() - (*count as f32 / peak) * (rect.height() - 3.0),
                    )
                })
                .collect();
            painter.add(egui::Shape::line(points, Stroke::new(1.5, color)));
        }
        ui.horizontal(|ui| {
            ui.small("0");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.small("65,535");
            });
        });
        egui::CollapsingHeader::new("RGB16 values")
            .id_salt("inspect-channel-values")
            .show_unindented(ui, |ui| {
                self.histogram.channel_table(ui, colors);
            });
    }

    fn preview(&mut self, ui: &mut Ui) {
        if matches!(self.source, FrameSource::Empty) {
            ui.centered_and_justified(|ui| {
                ui.weak("No frame selected");
            });
            return;
        }
        if self.mode == Mode::Repair {
            self.repair_canvas(ui);
            return;
        }
        let measuring = self.mode == Mode::Inspect && self.density.enabled;
        let sense = if measuring {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        };
        let (response, painter) = ui.allocate_painter(ui.available_size(), sense);
        let area = response.rect;
        let bounds = area.shrink2(vec2(
            24.0_f32.min(area.width() * 0.1),
            46.0_f32.min(area.height() * 0.2),
        ));
        let pixels = vec2(self.frame.width() as f32, self.frame.height() as f32);
        let scale = if self.actual_size {
            1.0 / ui.ctx().pixels_per_point()
        } else {
            (bounds.width() / pixels.x)
                .min(bounds.height() / pixels.y)
                .max(0.01)
        };
        let actual_pixels = self.mode == Mode::Inspect && self.actual_size;
        let mut image = Rect::from_center_size(area.center(), pixels * scale);
        if actual_pixels {
            use egui::emath::GuiRounding;
            image = image.round_to_pixels(ui.ctx().pixels_per_point());
        }
        painter.rect_filled(image.expand(5.0), 2, Color32::BLACK);
        if actual_pixels {
            self.paint_original_pixels(&painter, image, scale);
        } else {
            painter.image(
                self.texture.id(),
                image,
                Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        let sample = response
            .hover_pos()
            .filter(|p| image.contains(*p))
            .map(|pointer| {
                let x = (((pointer.x - image.left()) / scale) as u32).min(self.frame.width() - 1);
                let y = (((pointer.y - image.top()) / scale) as u32).min(self.frame.height() - 1);
                let offset = ((y * self.frame.width() + x) * 3) as usize;
                let rgb = self.frame.samples()[offset..offset + 3]
                    .try_into()
                    .expect("three channels");
                density::Sample { x, y, rgb }
            });
        if measuring {
            if self.density.update(sample, response.clicked()) {
                ui.ctx().request_repaint();
            }
            if let Some(sample) = self.density.locked {
                let point = image.min + vec2(sample.x as f32 + 0.5, sample.y as f32 + 0.5) * scale;
                painter.circle_stroke(point, 5.0, Stroke::new(3.0, Color32::BLACK));
                painter.circle_stroke(point, 5.0, Stroke::new(1.5, ribbon::ORANGE));
            }
        } else if let Some(density::Sample { x, y, rgb }) = sample {
            painter.text(
                area.left_bottom() + vec2(12.0, -12.0),
                Align2::LEFT_BOTTOM,
                format!("({x}, {y})   R {}   G {}   B {}", rgb[0], rgb[1], rgb[2]),
                FontId::monospace(11.0),
                theme::palette(ui).ink,
            );
        }
        let name = self.active_frame_name();
        let mode = self.display_label();
        painter.text(
            area.left_top() + vec2(12.0, 12.0),
            Align2::LEFT_TOP,
            format!("{name}  /  {mode}"),
            FontId::proportional(14.0),
            theme::palette(ui).muted,
        );
    }
}

fn preview_hint(carrier: Option<Carrier>) -> &'static str {
    match carrier {
        Some(Carrier::EpsonReflective) => {
            "Run a preview scan to check all four edges of the print before saving."
        }
        Some(_) => "Position the film in its holder, then run a preview scan.",
        None => "Choose a scanner to make a preview scan.",
    }
}

fn gate_message(carrier: Carrier) -> Option<(&'static str, &'static str)> {
    match carrier {
        Carrier::MountedSlide => Some((
            "Mounted slide",
            "Single frame without film transport. Slides open in transmission view.",
        )),
        Carrier::Empty => Some((
            "Empty film gate",
            "Load film before previewing or scanning.",
        )),
        Carrier::Unknown => Some((
            "Unrecognized film gate",
            "Check the film position before scanning.",
        )),
        Carrier::RestartRequired => Some((
            "Scanner restart required",
            "Film status 0x4d. Once idle, restart the scanner, check the strip and reconnect.",
        )),
        Carrier::StripStarting => Some((
            "Film gate starting",
            "The strip may need over a minute to settle. Refresh the status when ready for film transport.",
        )),
        Carrier::ExitGate => Some((
            "Film at exit",
            "Check the film position. Film transport is disabled.",
        )),
        Carrier::FilmStrip | Carrier::EpsonHolder | Carrier::EpsonReflective => None,
    }
}

fn section(ui: &mut Ui, title: &str) {
    ui.label(RichText::new(title).strong().size(14.0));
    ui.add_space(5.0);
}

fn display_name(path: &Path) -> &str {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("TIFF frame")
}

fn open_external(url: &str) -> io::Result<()> {
    let (program, prefix): (&str, &[&str]) = if cfg!(target_os = "macos") {
        ("/usr/bin/open", &[])
    } else if cfg!(target_os = "windows") {
        ("rundll32.exe", &["url.dll,FileProtocolHandler"])
    } else {
        ("xdg-open", &[])
    };
    let status = std::process::Command::new(program)
        .args(prefix)
        .arg(url)
        .status()
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("Could not open your browser: {error}"),
            )
        })?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "The browser launcher returned {status}."
        )))
    }
}

fn sidebar(ui: &mut Ui, id: &str, bounds: Rect, content: impl FnOnce(&mut Ui)) {
    ui.scope_builder(egui::UiBuilder::new().max_rect(bounds), |ui| {
        ui.set_clip_rect(ui.clip_rect().intersect(bounds));
        ribbon::floating_frame(ui).show(ui, |ui| {
            ui.set_width((bounds.width() - 18.0).max(0.0));
            egui::ScrollArea::vertical()
                .id_salt(id)
                .max_height((bounds.height() - 18.0).max(0.0))
                .show(ui, content);
        });
    });
}

impl SilverCraft {
    fn shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers};
        if ctx.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::T)) {
            self.new_tab(ctx);
        }
        if ctx.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::W))
            && self.tabs.len() > 1
        {
            self.close_tab(ctx);
        }
        if ctx.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::Comma)) {
            self.settings.open();
        }
        let tab = &mut self.tabs[self.active];
        if tab.picking_device && ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::F5))
        {
            tab.refresh_scanners(ctx);
        }
        if ctx.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::O)) {
            tab.open_dialog(ctx);
        }
        if ctx.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::S)) {
            if tab.mode == Mode::Repair {
                tab.save_repaired_copy(ctx);
            } else {
                tab.export();
            }
        }
        if matches!(tab.mode, Mode::Inspect | Mode::Repair)
            && tab.operation.is_none()
            && !ctx.text_edit_focused()
            && !egui::Popup::is_any_open(ctx)
        {
            if tab.mode == Mode::Repair {
                tab.repair_shortcuts(ctx);
            }
            if ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::ArrowUp)) {
                tab.step_frame(ctx, false);
            }
            if ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::ArrowDown)) {
                tab.step_frame(ctx, true);
            }
        }
    }
}

impl Workspace {
    fn work_surface(&mut self, ui: &mut Ui, scene: Rect) {
        if self.mode == Mode::Repair {
            self.load_repairs(ui.ctx());
        } else {
            self.repair.cancel_drag();
        }
        let left = self.mode != Mode::PositionFocus && scene.width() >= 540.0;
        let right =
            self.mode != Mode::Inspect || self.preferences.show_inspector || self.density.enabled;
        let side_width = (scene.width() * 0.19).clamp(150.0, 230.0);
        let mut preview = scene;
        if left {
            let frame =
                Rect::from_min_max(scene.min, pos2(scene.left() + side_width, scene.bottom()));
            sidebar(ui, "frame-list", frame, |ui| self.sources(ui));
            preview.min.x = frame.right() + 8.0;
        }
        if right {
            let frame =
                Rect::from_min_max(pos2(scene.right() - side_width, scene.top()), scene.max);
            sidebar(ui, "workspace-tools", frame, |ui| match self.mode {
                Mode::Capture => self.project_panel(ui),
                Mode::PositionFocus => self.position_panel(ui),
                Mode::Inspect => self.inspector(ui),
                Mode::Repair => self.repair_panel(ui),
                Mode::Export => self.export_panel(ui),
            });
            preview.max.x = frame.left() - 8.0;
        }
        ui.scope_builder(egui::UiBuilder::new().max_rect(preview), |ui| {
            ui.set_clip_rect(ui.clip_rect().intersect(preview));
            self.preview(ui);
        });
        if self.mode != Mode::Repair
            && preview.height() >= 170.0
            && !matches!(self.source, FrameSource::Empty)
        {
            self.preview_dock(ui.ctx(), preview);
        }
    }

    fn preview_dock(&mut self, ctx: &egui::Context, preview: Rect) {
        egui::Area::new(egui::Id::new("preview-dock"))
            .fixed_pos(pos2(preview.center().x - 55.0, preview.bottom() - 52.0))
            .order(egui::Order::Foreground)
            .fade_in(false)
            .show(ctx, |ui| {
                if ui.is_sizing_pass() {
                    ctx.request_discard("Measure the preview dock before painting");
                }
                ribbon::floating_frame(ui).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    ui.horizontal(|ui| {
                        if ribbon::icon_button(ui, Icon::Fit, "Fit frame", !self.actual_size)
                            .clicked()
                        {
                            self.actual_size = false;
                        }
                        if ribbon::icon_button(ui, Icon::Actual, "Actual pixels", self.actual_size)
                            .clicked()
                        {
                            self.actual_size = true;
                        }
                        if ribbon::icon_button(
                            ui,
                            Icon::Proof,
                            self.proof_label(),
                            self.invert_preview,
                        )
                        .clicked()
                        {
                            self.invert_preview = !self.invert_preview;
                            self.sync_preview(ctx);
                        }
                    });
                });
            });
    }
}

impl eframe::App for SilverCraft {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.packages.poll();
        let closing = ui.ctx().input(|input| input.viewport().close_requested());
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            tab.poll_tab(ui.ctx(), !closing && index == self.active);
        }
        if closing
            && self
                .tabs
                .iter()
                .any(|tab| tab.operation.is_some() && tab.dialog == DialogState::Idle)
        {
            self.tabs[self.active].status =
                "An operation is still running. Wait for it to finish before closing SilverCraft."
                    .into();
            for control in self.tabs.iter().filter_map(|tab| tab.series.as_ref()) {
                control.request_stop();
            }
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        while let Ok((label, result)) = self.link_receiver.try_recv() {
            if let Err(error) = result {
                self.link_error = Some(format!("{label}: {error}"));
            }
        }
        if self.tabs[self.active].frame_editor.is_none()
            && self.tabs[self.active].series_setup.is_none()
            && !self.settings.is_open()
        {
            self.shortcuts(ui.ctx());
        }
        self.appbar(ui);
        self.tabs[self.active].statusbar(ui, self.link_error.as_deref());
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(theme::palette(ui).canvas))
            .show(ui, |ui| {
                if self.tabs[self.active].picking_device {
                    self.start_page(ui);
                    return;
                }
                let tab = &mut self.tabs[self.active];
                let mut scene = ui.max_rect().shrink(8.0);
                let ribbon_bottom = tab.floating_ribbon(ui.ctx(), scene);
                scene.min.y = (ribbon_bottom + 8.0).clamp(scene.top(), scene.bottom());
                if scene.height() > 0.0 {
                    tab.work_surface(ui, scene);
                }
            });
        if let Some(prefs) = self.settings.show(
            ui.ctx(),
            &mut self.packages,
            self.tabs.iter().all(|tab| tab.operation.is_none()),
        ) {
            for tab in &mut self.tabs {
                tab.apply_preferences(ui.ctx(), prefs);
            }
        }
        self.tabs[self.active].show_frame_editor(ui.ctx());
        self.tabs[self.active].show_series_setup(ui.ctx());
    }
}

fn frame_index(count: usize, current: Option<usize>, forward: bool) -> Option<usize> {
    let last = count.checked_sub(1)?;
    Some(match (current, forward) {
        (Some(index), true) => (index + 1).min(last),
        (Some(index), false) => index.saturating_sub(1),
        (None, true) => 0,
        (None, false) => last,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialogs_ignore_missing_folders_and_regular_files() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("roll");
        std::fs::create_dir(&folder).unwrap();
        assert_eq!(dialog_directory(Some(&folder)), Some(folder.as_path()));
        std::fs::remove_dir(&folder).unwrap();
        assert!(dialog_directory(Some(&folder)).is_none());
        std::fs::write(&folder, b"synthetic").unwrap();
        assert!(dialog_directory(Some(&folder)).is_none());
        assert!(dialog_directory(None).is_none());

        // Simulate canceling the native dialog after the background check.
        let ctx = egui::Context::default();
        let mut tab = Workspace::new(&ctx, settings::Preferences::default());
        tab.status = "Ready".into();
        let (shown, opened) = mpsc::channel();
        tab.with_dialog_directory(&ctx, Some(folder), move |tab, _, hint| {
            assert!(hint.is_none());
            assert!(tab.operation.is_none());
            shown.send(std::thread::current().id()).unwrap();
        });
        assert!(tab.operation.is_some());
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while tab.operation.is_some() {
            assert!(std::time::Instant::now() < deadline);
            tab.poll_operation(&ctx);
            std::thread::yield_now();
        }
        assert_eq!(opened.try_recv().unwrap(), std::thread::current().id());
        assert_eq!(tab.status, "Ready");
        assert!(tab.folder.is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "Run explicitly under Xvfb with Zenity and an external Escape key"]
    fn zenity_cancels_with_a_removed_project() {
        assert_eq!(
            std::env::var("SILVERCRAFT_ZENITY_SMOKE").as_deref(),
            Ok("1")
        );
        let ctx = egui::Context::default();
        let mut tab = Workspace::new(&ctx, settings::Preferences::default());
        let project = tempfile::tempdir().unwrap();
        let missing = project.path().to_owned();
        tab.folder = Some(missing.clone());
        project.close().unwrap();
        tab.status = "Ready".into();

        // Exercise the real chooser without launching the desktop or discovery.
        // CI independently verifies that the folder dialog became visible.
        tab.choose_project(&ctx);
        while tab.operation.is_some() {
            std::thread::sleep(Duration::from_millis(10));
            tab.poll_operation(&ctx);
        }
        assert_eq!(tab.folder.as_ref(), Some(&missing));
        assert_eq!(tab.status, "Ready");
        assert!(!missing.exists());
    }

    #[test]
    fn hidden_tabs_defer_only_their_own_dialog() {
        let ctx = egui::Context::default();
        let mut origin = Workspace::new(&ctx, settings::Preferences::default());
        let mut other = Workspace::new(&ctx, settings::Preferences::default());
        let (send, receive) = mpsc::channel();
        origin.operation = Some(receive);
        origin.dialog = DialogState::Checking;
        let volume = tempfile::tempdir().unwrap();
        let dialog = Operation::ShowDialog(
            Some(volume.path().to_owned()),
            Box::new(|tab, _, hint| {
                assert!(
                    hint.is_none(),
                    "must not pass a hint checked before the tab was hidden"
                );
                assert!(tab.dialog == DialogState::Idle);
                tab.folder = Some(PathBuf::from("chosen"));
            }),
        );
        assert!(send.send(Ok(dialog)).is_ok());
        origin.poll_tab(&ctx, false);
        volume.close().unwrap();
        other.poll_tab(&ctx, true);
        assert!(origin.operation.is_some());
        assert!(origin.folder.is_none() && other.folder.is_none());

        let (send, receive) = mpsc::channel();
        other.operation = Some(receive);
        assert!(
            send.send(Err(io::Error::other("synthetic failure")))
                .is_ok()
        );
        other.poll_tab(&ctx, false);
        assert!(other.operation.is_none());
        assert!(other.status.contains("synthetic failure"));
        origin.poll_tab(&ctx, true);
        assert!(origin.operation.is_none());
        assert_eq!(origin.folder.as_deref(), Some(Path::new("chosen")));
        assert!(other.folder.is_none());
    }

    #[test]
    fn stalled_dialog_probe_falls_back_without_queueing_more_lookups() {
        let slot = Mutex::new(None);
        let folder = Path::new("synthetic-share");
        let (release, blocked) = mpsc::channel();
        let (started, running) = mpsc::channel();
        let limit = Duration::from_secs(5);
        let ui = std::thread::current().id();
        let hint = check_directory(folder, &slot, Duration::ZERO, move |_| {
            started.send(std::thread::current().id()).unwrap();
            blocked.recv_timeout(limit).unwrap();
            true
        });
        assert!(hint.is_none());
        assert_ne!(running.recv_timeout(limit).unwrap(), ui);

        let (attempted, attempts) = mpsc::channel();
        for _ in 0..8 {
            let attempted = attempted.clone();
            assert!(
                check_directory(folder, &slot, limit, move |_| {
                    attempted.send(()).unwrap();
                    true
                })
                .is_none()
            );
        }
        drop(attempted);
        assert!(matches!(
            attempts.try_recv(),
            Err(TryRecvError::Disconnected)
        ));

        // A late success must never become another dialog's starting folder.
        release.send(()).unwrap();
        slot.lock().unwrap().take().unwrap().join().unwrap();
        assert!(check_directory(folder, &slot, limit, |_| false).is_none());
        assert_eq!(
            check_directory(folder, &slot, limit, |_| true),
            Some(folder)
        );
    }

    #[test]
    fn gate_notices_distinguish_mounted_empty_and_unrecognized_media_from_the_holder() {
        assert_eq!(
            gate_message(Carrier::MountedSlide).unwrap().0,
            "Mounted slide"
        );
        assert_eq!(gate_message(Carrier::Empty).unwrap().0, "Empty film gate");
        assert!(gate_message(Carrier::Unknown).is_some());
        assert!(
            gate_message(Carrier::RestartRequired)
                .unwrap()
                .1
                .contains("0x4d")
        );
        assert!(gate_message(Carrier::StripStarting).is_some());
        assert!(gate_message(Carrier::ExitGate).is_some());
        assert!(gate_message(Carrier::EpsonHolder).is_none());
        assert!(gate_message(Carrier::EpsonReflective).is_none());
        assert!(preview_hint(Some(Carrier::EpsonReflective)).contains("print"));
        assert!(preview_hint(Some(Carrier::EpsonHolder)).contains("holder"));
        assert!(gate_message(Carrier::FilmStrip).is_none());
    }

    #[test]
    fn inspect_actual_pixels_shows_the_same_single_pixel_as_the_density_meter() {
        let ctx = egui::Context::default();
        let mut tab = Workspace::new(&ctx, settings::Preferences::default());
        let mut rgb = vec![0; 6002 * 10 * 3];
        // The odd center row and column are skipped by the reduced preview.
        let offset = (5 * 6002 + 3001) * 3;
        let sample = [0x12ab, 0x34cd, 0x56ef];
        rgb[offset..offset + 3].copy_from_slice(&sample);
        tab.frame = Arc::new(RawFrame::new(6002, 10, rgb).unwrap());
        tab.source = FrameSource::Replay;
        tab.mode = Mode::Inspect;
        tab.actual_size = true;
        tab.invert_preview = false;
        tab.density.enabled = true;
        tab.sync_preview(&ctx);
        assert!(tab.texture.size()[0] < 6002);
        let input = |events| egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(512., 100.))),
            events,
            ..Default::default()
        };
        let mut target = Pos2::ZERO;
        let output = ctx.run_ui(input(vec![]), |ui| {
            target = ui.available_rect_before_wrap().center() + vec2(0.5, 0.5);
            tab.preview(ui);
        });
        let displayed = output.textures_delta.set.values().flatten().any(|delta| {
            let egui::ImageData::Color(image) = &delta.image;
            image.size[0] <= 256 && image.pixels.contains(&Color32::from_rgb(0x12, 0x34, 0x56))
        });
        output.drop_without_applying_deltas();
        assert!(displayed);

        let button = |pressed| egui::Event::PointerButton {
            pos: target,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let events = vec![
            egui::Event::PointerMoved(target),
            button(true),
            button(false),
        ];
        ctx.run_ui(input(events), |ui| tab.preview(ui))
            .drop_without_applying_deltas();
        let locked = tab.density.locked.unwrap();
        assert_eq!((locked.x, locked.y, locked.rgb), (3001, 5, sample));
    }

    #[test]
    fn folder_change_clears_geometry_when_destination_settings_are_unavailable() {
        let project = tempfile::tempdir().unwrap();
        let empty = tempfile::tempdir().unwrap();
        let invalid = tempfile::tempdir().unwrap();
        std::fs::write(invalid.path().join(folder::FILE_NAME), "invalid").unwrap();
        let ctx = egui::Context::default();
        let mut workspace = Workspace::new(&ctx, settings::Preferences::default());
        let scan_area = ScanArea {
            x_um: 1_000,
            y_um: 2_000,
            width_um: 10_000,
            height_um: 5_000,
        };
        workspace.folder_settings.resolution_ppi = Some(150);
        workspace.folder_settings.scan_area = Some(scan_area);
        workspace.set_project(&ctx, project.path().to_owned());
        assert_eq!(workspace.folder_settings.resolution_ppi, Some(150));
        assert_eq!(workspace.folder_settings.scan_area, Some(scan_area));
        workspace.folder_settings.filename_prefix = "Custom name".into();
        workspace.folder_settings.next_number = 17;
        for destination in [empty.path(), invalid.path()] {
            workspace.folder_settings.resolution_ppi = Some(150);
            workspace.folder_settings.scan_area = Some(scan_area);
            workspace.set_project(&ctx, destination.to_owned());
            assert!(workspace.folder_settings.resolution_ppi.is_none());
            assert!(workspace.folder_settings.scan_area.is_none());
            assert_eq!(workspace.folder_settings.filename_prefix, "Custom name");
            assert_eq!(workspace.folder_settings.next_number, 17);
        }
    }
}
