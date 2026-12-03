mod ribbon;
mod settings;

use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, RichText, Stroke, TextureHandle, Ui, pos2, vec2,
};
use reflecta_rps10m::calibration::ShadingCalibration;
use reflecta_rps10m::film_nudge::{MAX_NUDGE_STEPS, NOMINAL_STEP_MM};
use ribbon::{Icon, Mode};
use scanner_interface::{RawFrame, replay_frame};
use silvercraft::{
    FilmDirection, FocusReport, NudgeReport, ScanFocusReport, ScannerCandidate, ScannerSelection,
    export_replay, open_rgb16_tiff_with_shading, scanner_candidates,
};
use std::{
    io,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
};

enum Operation {
    Saved {
        path: PathBuf,
        focus: Option<ScanFocusReport>,
    },
    Moved(silvercraft::FilmMove),
    Nudged(NudgeReport),
    Focus {
        report: FocusReport,
        requested: Option<u8>,
    },
    Inventory(Vec<ScannerCandidate>),
    Connected(ScannerSelection),
}

pub fn launch(paths: Vec<PathBuf>) -> eframe::Result {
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
    eframe::run_native(
        "SilverCraft",
        options,
        Box::new(move |cc| Ok(Box::new(Workspace::new(&cc.egui_ctx, paths)))),
    )
}

struct Workspace {
    frame: RawFrame,
    shading: Option<ShadingCalibration>,
    files: Vec<PathBuf>,
    selected: Option<usize>,
    operation: Option<Receiver<io::Result<Operation>>>,
    link_sender: Sender<(&'static str, io::Result<()>)>,
    link_receiver: Receiver<(&'static str, io::Result<()>)>,
    link_error: Option<String>,
    texture: TextureHandle,
    histogram: [[usize; 64]; 3],
    candidates: Vec<ScannerCandidate>,
    candidate_location: Option<String>,
    scanner: Option<ScannerSelection>,
    inventory_loaded: bool,
    mode: Mode,
    settings: settings::Settings,
    invert_preview: bool,
    actual_size: bool,
    focus_input: u8,
    scan_focus: Option<u8>,
    reported_focus: Option<u8>,
    nudge_steps: u8,
    status: String,
}

impl Workspace {
    fn new(ctx: &egui::Context, paths: Vec<PathBuf>) -> Self {
        ctx.set_theme(egui::Theme::Light);
        ctx.global_style_mut(|style| {
            style.visuals.panel_fill = ribbon::CANVAS;
            style.visuals.window_fill = Color32::WHITE;
            style.visuals.selection.bg_fill = ribbon::TINT;
            style.visuals.selection.stroke = Stroke::new(1.0, ribbon::ORANGE);
            style.visuals.override_text_color = Some(ribbon::INK);
            style.spacing.button_padding = vec2(9.0, 4.0);
        });
        let settings = settings::Settings::load(ctx);
        let (link_sender, link_receiver) = mpsc::channel();
        let frame = replay_frame();
        let (texture, histogram) = Self::texture(ctx, &frame, false, None);
        let mut workspace = Self {
            files: Vec::new(),
            selected: None,
            operation: None,
            link_sender,
            link_receiver,
            link_error: None,
            frame,
            shading: None,
            texture,
            histogram,
            candidates: Vec::new(),
            candidate_location: None,
            scanner: None,
            inventory_loaded: false,
            mode: Mode::Capture,
            settings,
            invert_preview: false,
            actual_size: false,
            focus_input: 1,
            scan_focus: None,
            reported_focus: None,
            nudge_steps: 1,
            status: String::new(),
        };
        workspace.add_files(ctx, paths);
        workspace
    }

    fn texture(
        ctx: &egui::Context,
        frame: &RawFrame,
        invert: bool,
        shading: Option<&ShadingCalibration>,
    ) -> (TextureHandle, [[usize; 64]; 3]) {
        // A per-channel film-base estimate makes a color negative legible. The
        // display transform is never written to the archival samples.
        let (w, h) = (frame.width() as usize, frame.height() as usize);
        let shading = shading.filter(|calibration| invert && calibration.columns().len() == w);
        let proof_pixel =
            |x, pixel| shading.map_or(pixel, |calibration| calibration.correct_pixel(x, pixel));
        let mut bins = [[0_usize; 1024]; 3];
        for row in frame.samples().chunks_exact(w * 3) {
            for (x, &pixel) in row.as_chunks::<3>().0.iter().enumerate() {
                for (hist, value) in bins.iter_mut().zip(proof_pixel(x, pixel)) {
                    hist[usize::from(value >> 6)] += 1;
                }
            }
        }
        let mut limits = [(0.0, 65535.0); 3];
        if invert {
            let n = frame.samples().len() / 3;
            for (bound, hist) in limits.iter_mut().zip(&bins) {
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
                *bound = (low, quantile(n - 1 - n / 200).max(low + 1.0));
            }
        }
        let histogram =
            bins.map(|bins| std::array::from_fn(|i| bins[i * 16..(i + 1) * 16].iter().sum()));
        let max_side = ctx.input(|i| i.max_texture_side).clamp(1, 4096);
        let step = (frame.width().max(frame.height()) as usize).div_ceil(max_side);
        let mut rgb = Vec::with_capacity(w.div_ceil(step) * h.div_ceil(step) * 3);
        for row in frame.samples().chunks_exact(w * 3).step_by(step) {
            for (x, &pixel) in row.as_chunks::<3>().0.iter().enumerate().step_by(step) {
                for (value, &(low, high)) in proof_pixel(x, pixel).into_iter().zip(&limits) {
                    let byte = if invert {
                        let density = ((high + 1.0) / (f32::from(value) + 1.0)).ln();
                        let range = ((high + 1.0) / (low + 1.0)).ln();
                        (255.0 * (density / range).clamp(0.0, 1.0).sqrt()) as u8
                    } else {
                        (value >> 8) as u8
                    };
                    rgb.push(byte);
                }
            }
        }
        let image = egui::ColorImage::from_rgb([w.div_ceil(step), h.div_ceil(step)], &rgb);
        (
            ctx.load_texture("film-preview", image, egui::TextureOptions::LINEAR),
            histogram,
        )
    }

    fn add_files(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        if let Some(first) = paths.first().cloned() {
            for path in paths {
                if !self.files.contains(&path) {
                    self.files.push(path);
                }
            }
            if let Some(index) = self.files.iter().position(|p| p == &first) {
                self.open_file(ctx, index);
            }
        }
    }

    fn open_file(&mut self, ctx: &egui::Context, index: usize) {
        let path = &self.files[index];
        match open_rgb16_tiff_with_shading(path) {
            Ok((frame, shading)) => {
                self.frame = frame;
                self.shading = shading;
                self.selected = Some(index);
                let settings = self.settings.preferences();
                self.actual_size = settings.actual_pixels;
                self.invert_preview = settings.positive_preview;
                (self.texture, self.histogram) =
                    Self::texture(ctx, &self.frame, self.invert_preview, self.shading.as_ref());
                self.status = format!("Opened {}", display_name(path));
            }
            Err(error) => self.status = format!("Could not open {}: {error}", path.display()),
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

    fn poll_operation(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.operation else { return };
        let result = match rx.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(io::Error::other("Scanner worker stopped.")),
            Ok(result) => result,
        };
        self.operation = None;
        match result {
            Ok(Operation::Saved { path, focus }) => {
                self.add_files(ctx, vec![path]);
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
                    self.scan_focus = requested;
                }
                self.status = format!(
                    "Device reports focus {} · strip index {}",
                    report.current, report.relative_index
                );
            }
            Ok(Operation::Inventory(candidates)) => {
                self.inventory_loaded = true;
                if self.scanner.as_ref().is_some_and(|scanner| {
                    !candidates
                        .iter()
                        .any(|candidate| candidate.location == scanner.location)
                }) {
                    self.disconnect();
                }
                self.candidate_location = self.candidate_location.take().filter(|location| {
                    candidates
                        .iter()
                        .any(|candidate| &candidate.location == location)
                });
                self.candidates = candidates;
                self.status = if self.candidates.is_empty() {
                    "No matching USB scanner found".into()
                } else {
                    "USB inventory refreshed".into()
                };
            }
            Ok(Operation::Connected(scanner)) => {
                self.reported_focus = None;
                self.scan_focus = None;
                self.status = format!(
                    "Connected · {} · firmware {}",
                    scanner.model, scanner.firmware
                );
                self.scanner = Some(scanner);
            }
            Err(error) => {
                self.reported_focus = None;
                self.status = error.to_string();
            }
        }
    }

    fn scan_focus_label(&self) -> String {
        self.scan_focus.map_or_else(
            || "Profile focus 1".into(),
            |value| format!("Manual focus {value}"),
        )
    }

    fn open_dialog(&mut self, ctx: &egui::Context) {
        if let Some(paths) = rfd::FileDialog::new()
            .add_filter("16-bit RGB TIFF", &["tif", "tiff"])
            .pick_files()
        {
            self.add_files(ctx, paths);
        }
    }

    fn load_replay(&mut self, ctx: &egui::Context) {
        self.selected = None;
        self.frame = replay_frame();
        self.shading = None;
        self.invert_preview = false;
        self.sync_preview(ctx);
        self.status = "Synthetic replay loaded".into();
    }

    fn sync_preview(&mut self, ctx: &egui::Context) {
        (self.texture, self.histogram) =
            Self::texture(ctx, &self.frame, self.invert_preview, self.shading.as_ref());
    }

    fn refresh_scanners(&mut self, ctx: &egui::Context) {
        self.start_operation(ctx, "Finding USB scanners…", || {
            scanner_candidates().map(Operation::Inventory)
        });
    }

    fn disconnect(&mut self) {
        self.scanner = None;
        self.scan_focus = None;
        self.reported_focus = None;
    }

    fn start_scan(&mut self, ctx: &egui::Context) {
        let Some(scanner) = self.scanner.clone() else {
            return;
        };
        let Some(path) = rfd::FileDialog::new()
            .set_title("Save current film frame at 1250 ppi")
            .add_filter("16-bit RGB TIFF", &["tif", "tiff"])
            .set_file_name("film-frame.tif")
            .save_file()
        else {
            return;
        };
        let focus = self.scan_focus;
        let message = format!("Scanning at 1250 ppi · {}…", self.scan_focus_label());
        self.start_operation(ctx, &message, move || {
            let report = scanner.scan(&path, focus)?;
            Ok(Operation::Saved {
                path,
                focus: report.focus,
            })
        });
    }

    fn position_and_focus(&mut self, ui: &mut Ui) {
        let idle = self.operation.is_none();
        let whole = idle
            && self
                .scanner
                .as_ref()
                .is_some_and(|s| s.capabilities.frame_transport);
        let fine = idle
            && self
                .scanner
                .as_ref()
                .is_some_and(|s| s.capabilities.fine_transport);
        let focus = idle
            && self
                .scanner
                .as_ref()
                .is_some_and(|s| s.capabilities.manual_focus);
        ribbon::group(ui, "Whole frame", 159.0, |ui| {
            for (label, icon, direction) in [
                ("Previous", Icon::Previous, FilmDirection::Previous),
                ("Next frame", Icon::Next, FilmDirection::Next),
            ] {
                if ribbon::action(ui, icon, label, whole, false).clicked()
                    && let Some(scanner) = self.scanner.clone()
                {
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
                    ui.label(RichText::new("Steps").size(10.5).color(ribbon::MUTED));
                    ui.add_sized(
                        vec2(62.0, 25.0),
                        egui::DragValue::new(&mut self.nudge_steps).range(1..=MAX_NUDGE_STEPS),
                    )
                    .on_hover_text("Motor steps per request");
                    ui.small(format!(
                        "{:.3} mm",
                        f64::from(self.nudge_steps) * NOMINAL_STEP_MM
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
                    let steps = self.nudge_steps;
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
            ui.add_enabled_ui(focus, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(60.0);
                    ui.label(RichText::new("Manual").size(10.5).color(ribbon::MUTED));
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
                idle && self.scan_focus.is_some(),
                self.scan_focus.is_none(),
            )
            .on_hover_text("Use profile focus 1 when scanning")
            .clicked()
            {
                self.scan_focus = None;
                self.status = "Next scan will use profile focus 1".into();
            }
        });
    }

    fn export(&mut self) {
        let path = rfd::FileDialog::new()
            .set_title("Export uncorrected 16-bit TIFF")
            .add_filter("16-bit RGB TIFF", &["tif", "tiff"])
            .set_file_name(if self.selected.is_some() {
                "film-copy.tif"
            } else {
                "synthetic-negative.tif"
            })
            .save_file();
        if let Some(path) = path {
            let result = match self.selected {
                Some(index) => copy_tiff(&self.files[index], &path),
                None => export_replay(&path).map(|_| ()),
            };
            self.status = match result {
                Ok(_) => format!("Saved {}", path.display()),
                Err(error) => format!("Export failed: {error}"),
            };
        }
    }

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
                    let compact = ui.available_width() < 510.0;
                    ui.spacing_mut().item_spacing.x = 5.0;
                    ui.visuals_mut().override_text_color = Some(ribbon::CHROME_TEXT);
                    ui.visuals_mut().widgets.hovered.weak_bg_fill = Color32::from_rgb(54, 59, 69);
                    if ui.available_width() >= 350.0 {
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
                        ui.button(RichText::new("File").color(ribbon::CHROME_TEXT))
                    }).inner;
                    egui::Popup::menu(&file).show(|ui| {
                        ui.visuals_mut().override_text_color = Some(ribbon::INK);
                        if ui.button("Open TIFFs…").clicked() {
                            ui.close();
                            self.open_dialog(ui.ctx());
                        }
                        if ui.button("Save RGB16 TIFF…").clicked() {
                            ui.close();
                            self.export();
                        }
                        if ui.button("Synthetic replay").clicked() {
                            ui.close();
                            self.load_replay(ui.ctx());
                        }
                        if compact && !self.files.is_empty() {
                            ui.separator();
                            let mut picked = None;
                            for (index, path) in self.files.iter().enumerate() {
                                if ui.selectable_label(self.selected == Some(index), display_name(path)).clicked() {
                                    picked = Some(index);
                                }
                            }
                            if let Some(index) = picked {
                                ui.close();
                                self.open_file(ui.ctx(), index);
                            }
                        }
                    });
                    if !compact {
                        if ribbon::icon_button(ui, Icon::Open, "Open TIFFs", false).clicked() {
                            self.open_dialog(ui.ctx());
                        }
                        if ribbon::icon_button(ui, Icon::Save, "Save RGB16 TIFF", false).clicked() {
                            self.export();
                        }
                        ui.separator();
                        let room = (ui.available_width() - 231.0).max(0.0);
                        ui.allocate_ui_with_layout(
                            vec2(room, 28.0), egui::Layout::left_to_right(egui::Align::Center),
                            |ui| self.document_tabs(ui),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(concat!("v", env!("CARGO_PKG_VERSION"))).size(12.0)
                            .color(Color32::from_rgb(186, 191, 202)));
                        if ribbon::icon_button(ui, Icon::Settings, "Settings", false).clicked() {
                            self.settings.open();
                        }
                        for (label, url, tooltip) in [
                            ("New issue", "https://github.com/Maierhofer-Technology/SilverCraft/issues/new/choose", "Open the SilverCraft issue form in your browser"),
                            ("Ko-fi", "https://ko-fi.com/maierhofertechnology", "Open Maierhofer Technology’s Ko-fi page in your browser"),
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

    fn document_tabs(&mut self, ui: &mut Ui) {
        let mut picked = None;
        egui::ScrollArea::horizontal()
            .id_salt("document-tabs")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::selectable(self.selected.is_none(), "Synthetic replay")
                                .fill(Color32::from_rgb(51, 56, 67)),
                        )
                        .clicked()
                    {
                        picked = Some(None);
                    }
                    for (index, path) in self.files.iter().enumerate() {
                        let selected = self.selected == Some(index);
                        if ui
                            .add(egui::Button::selectable(selected, display_name(path)).fill(
                                if selected {
                                    Color32::from_rgb(51, 56, 67)
                                } else {
                                    Color32::TRANSPARENT
                                },
                            ))
                            .on_hover_text(display_name(path))
                            .clicked()
                        {
                            picked = Some(Some(index));
                        }
                    }
                });
            });
        match picked {
            Some(Some(index)) => self.open_file(ui.ctx(), index),
            Some(None) => self.load_replay(ui.ctx()),
            None => {}
        }
    }

    fn statusbar(&self, ui: &mut Ui) {
        egui::Panel::bottom("status")
            .frame(
                egui::Frame::NONE
                    .fill(Color32::WHITE)
                    .stroke(Stroke::new(1.0, ribbon::LINE))
                    .inner_margin(8),
            )
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.small(if self.operation.is_some() {
                        "Working"
                    } else {
                        "Ready"
                    });
                    ui.separator();
                    ui.small(
                        self.scanner
                            .as_ref()
                            .map_or("Offline", |scanner| scanner.model.as_str()),
                    );
                    ui.separator();
                    ui.small(format!(
                        "{} × {} px · RGB16",
                        self.frame.width(),
                        self.frame.height()
                    ));
                    if self.operation.is_some() {
                        ui.spinner();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.small("Maierhofer-Technology");
                    });
                });
                if !self.status.is_empty() {
                    ui.label(RichText::new(&self.status).small().color(ribbon::MUTED));
                }
                if let Some(error) = &self.link_error {
                    ui.label(RichText::new(error).small().color(ribbon::MUTED));
                }
            });
    }

    fn floating_ribbon(&mut self, ctx: &egui::Context, scene: Rect) -> f32 {
        let width = (scene.width() - 124.0).max(70.0);
        let compact = width < 440.0 || scene.height() < 380.0;
        let height = if self.mode == Mode::PositionFocus && width < 750.0 && !compact {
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
                ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
                ui.horizontal_top(|ui| {
                    picked = ribbon::switcher(ui, self.mode, height);
                    ribbon::floating_frame().show(ui, |ui| {
                        ui.set_width(width);
                        ui.set_min_height(height - 18.0);
                        ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                        egui::Frame::NONE
                            .fill(ribbon::TINT)
                            .corner_radius(4)
                            .inner_margin(egui::Margin::symmetric(8, 4))
                            .show(ui, |ui| ui.strong(self.mode.heading()));
                        ui.separator();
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
                let idle = self.operation.is_none();
                let can_scan = idle
                    && self
                        .scanner
                        .as_ref()
                        .is_some_and(|s| s.capabilities.capture);
                ribbon::group(ui, "Scanner", 159.0, |ui| {
                    if ribbon::action(ui, Icon::Refresh, "Refresh USB", idle, false).clicked() {
                        self.refresh_scanners(ui.ctx());
                    }
                    if ribbon::action(ui, Icon::Scan, "Scan frame…", can_scan, false).clicked() {
                        self.start_scan(ui.ctx());
                    }
                });
                ui.separator();
                ribbon::group(ui, "Frames", 82.0, |ui| {
                    if ribbon::action(ui, Icon::Open, "Open TIFFs…", true, false).clicked() {
                        self.open_dialog(ui.ctx());
                    }
                });
            }
            Mode::PositionFocus => self.position_and_focus(ui),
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
                ribbon::group(ui, "Negative", 159.0, |ui| {
                    if ribbon::action(ui, Icon::Scan, "Transmission", true, !self.invert_preview)
                        .clicked()
                    {
                        self.invert_preview = false;
                        self.sync_preview(ui.ctx());
                    }
                    if ribbon::action(ui, Icon::Proof, "Positive proof", true, self.invert_preview)
                        .clicked()
                    {
                        self.invert_preview = true;
                        self.sync_preview(ui.ctx());
                    }
                });
            }
            Mode::Export => ribbon::group(ui, "Archival output", 82.0, |ui| {
                if ribbon::action(ui, Icon::Save, "Save TIFF…", true, false).clicked() {
                    self.export();
                }
            }),
        }
    }

    fn sources(&mut self, ui: &mut Ui) {
        section(ui, "Frames");
        for index in 0..self.files.len() {
            let path = &self.files[index];
            if ui
                .selectable_label(self.selected == Some(index), display_name(path))
                .on_hover_text(display_name(path))
                .clicked()
            {
                self.open_file(ui.ctx(), index);
            }
        }
        if ui
            .selectable_label(self.selected.is_none(), "Synthetic replay")
            .clicked()
        {
            self.load_replay(ui.ctx());
        }
    }

    fn scanner_panel(&mut self, ui: &mut Ui) {
        section(ui, "Scanner");
        if let Some(scanner) = &self.scanner {
            ui.strong(&scanner.model);
            ui.small(format!("Firmware {}", scanner.firmware));
            ui.label(self.scan_focus_label());
            if ui
                .add_enabled(self.operation.is_none(), egui::Button::new("Disconnect"))
                .clicked()
            {
                self.disconnect();
                self.status = "Scanner disconnected".into();
            }
            return;
        }
        ui.weak("Offline");
        let selected = self.candidate_location.as_ref().and_then(|location| {
            self.candidates
                .iter()
                .find(|candidate| &candidate.location == location)
        });
        let name = selected.map_or("Choose a scanner", |candidate| candidate.family);
        egui::ComboBox::from_id_salt("scanner-source")
            .selected_text(name)
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for candidate in &self.candidates {
                    let label = format!("{} · {}", candidate.family, candidate.location);
                    ui.selectable_value(
                        &mut self.candidate_location,
                        Some(candidate.location.clone()),
                        label,
                    );
                }
            });
        let chosen = self.candidate_location.as_ref().and_then(|location| {
            self.candidates
                .iter()
                .find(|candidate| &candidate.location == location)
                .cloned()
        });
        let connectable = chosen
            .as_ref()
            .is_some_and(|candidate| candidate.capture_requires_identification);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    self.operation.is_none() && connectable,
                    egui::Button::new("Connect"),
                )
                .clicked()
                && let Some(candidate) = chosen.clone()
            {
                self.start_operation(ui.ctx(), "Identifying the selected scanner…", move || {
                    ScannerSelection::connect(&candidate).map(Operation::Connected)
                });
            }
            if ui
                .add_enabled(self.operation.is_none(), egui::Button::new("Find scanners"))
                .clicked()
            {
                self.refresh_scanners(ui.ctx());
            }
        });
        if self.inventory_loaded && self.candidates.is_empty() {
            ui.weak("No compatible USB candidate found.");
        } else if chosen.is_some() && !connectable {
            ui.weak("USB discovery only for this family.");
        }
    }

    fn position_panel(&self, ui: &mut Ui) {
        section(ui, "Film gate");
        if self.scanner.is_some() {
            ui.label(format!(
                "{:.3} mm nominal travel",
                f64::from(self.nudge_steps) * NOMINAL_STEP_MM
            ));
            ui.separator();
            ui.small("Next scan");
            ui.strong(self.scan_focus_label());
            if let Some(value) = self.reported_focus {
                ui.small(format!("Device reported focus {value}"));
            }
        } else {
            ui.weak("Connect a scanner in Capture to use film and focus controls.");
        }
    }

    fn export_panel(&self, ui: &mut Ui) {
        section(ui, "Output");
        ui.strong(
            self.selected
                .map_or("Synthetic replay", |index| display_name(&self.files[index])),
        );
        ui.label("RGB16 TIFF");
        ui.small(format!(
            "{} × {} px",
            self.frame.width(),
            self.frame.height()
        ));
    }

    fn inspector(&self, ui: &mut Ui) {
        section(ui, "Frame properties");
        for (name, value) in [
            (
                "Source",
                if self.selected.is_some() {
                    "TIFF file"
                } else {
                    "Synthetic replay"
                }
                .into(),
            ),
            (
                "Dimensions",
                format!("{} × {} px", self.frame.width(), self.frame.height()),
            ),
            ("Sample format", "RGB · 16-bit unsigned".into()),
            (
                "Preview",
                if self.invert_preview {
                    "Positive proof"
                } else {
                    "Transmission"
                }
                .into(),
            ),
        ] {
            ui.small(RichText::new(name).color(ribbon::MUTED));
            ui.label(value);
            ui.add_space(9.0);
        }
        ui.separator();
        section(ui, "Sample histogram");
        let (response, painter) =
            ui.allocate_painter(vec2(ui.available_width(), 64.0), egui::Sense::hover());
        let rect = response.rect;
        painter.rect_filled(rect, 3, ribbon::CANVAS);
        let peak = *self.histogram.iter().flatten().max().unwrap_or(&1) as f32;
        let colors = [
            Color32::from_rgb(192, 75, 60),
            Color32::from_rgb(73, 134, 91),
            Color32::from_rgb(61, 104, 181),
        ];
        for (bins, color) in self.histogram.iter().zip(colors) {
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
    }

    fn preview(&self, ui: &mut Ui) {
        let (response, painter) = ui.allocate_painter(ui.available_size(), egui::Sense::hover());
        let area = response.rect;
        let bounds = area.shrink2(vec2(24.0, 46.0));
        let pixels = vec2(self.frame.width() as f32, self.frame.height() as f32);
        let scale = if self.actual_size {
            1.0 / ui.ctx().pixels_per_point()
        } else {
            (bounds.width() / pixels.x)
                .min(bounds.height() / pixels.y)
                .max(0.01)
        };
        let image = Rect::from_center_size(area.center(), pixels * scale);
        painter.rect_filled(image.expand(5.0), 2, Color32::BLACK);
        painter.image(
            self.texture.id(),
            image,
            Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
            Color32::WHITE,
        );
        if let Some(pointer) = response.hover_pos().filter(|p| image.contains(*p)) {
            let x = (((pointer.x - image.left()) / scale) as u32).min(self.frame.width() - 1);
            let y = (((pointer.y - image.top()) / scale) as u32).min(self.frame.height() - 1);
            let offset = ((y * self.frame.width() + x) * 3) as usize;
            let rgb = &self.frame.samples()[offset..offset + 3];
            painter.text(
                area.left_bottom() + vec2(12.0, -12.0),
                Align2::LEFT_BOTTOM,
                format!("({x}, {y})   R {}   G {}   B {}", rgb[0], rgb[1], rgb[2]),
                FontId::monospace(11.0),
                ribbon::INK,
            );
        }
        let name = self
            .selected
            .and_then(|i| self.files[i].file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("Synthetic negative");
        let mode = if self.invert_preview {
            "Positive proof"
        } else {
            "Transmission"
        };
        painter.text(
            area.left_top() + vec2(12.0, 12.0),
            Align2::LEFT_TOP,
            format!("{name}  /  {mode}"),
            FontId::proportional(14.0),
            ribbon::MUTED,
        );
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
        ribbon::floating_frame().show(ui, |ui| {
            ui.set_width((bounds.width() - 18.0).max(0.0));
            egui::ScrollArea::vertical()
                .id_salt(id)
                .max_height((bounds.height() - 18.0).max(0.0))
                .show(ui, content);
        });
    });
}

impl Workspace {
    fn shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers};
        if ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::F5)) {
            self.refresh_scanners(ctx);
        }
        if ctx.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::Comma)) {
            self.settings.open();
        }
        if ctx.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::O)) {
            self.open_dialog(ctx);
        }
        if ctx.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::S)) {
            self.export();
        }
    }

    fn work_surface(&mut self, ui: &mut Ui, scene: Rect) {
        let left = self.mode != Mode::PositionFocus && scene.width() >= 540.0;
        let right = self.mode != Mode::Inspect || self.settings.preferences().show_inspector;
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
                Mode::Capture => self.scanner_panel(ui),
                Mode::PositionFocus => self.position_panel(ui),
                Mode::Inspect => self.inspector(ui),
                Mode::Export => self.export_panel(ui),
            });
            preview.max.x = frame.left() - 8.0;
        }
        ui.scope_builder(egui::UiBuilder::new().max_rect(preview), |ui| {
            ui.set_clip_rect(ui.clip_rect().intersect(preview));
            self.preview(ui);
        });
        if preview.height() >= 170.0 {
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
                ribbon::floating_frame().show(ui, |ui| {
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
                            "Positive proof",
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

impl eframe::App for Workspace {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.poll_operation(ui.ctx());
        while let Ok((label, result)) = self.link_receiver.try_recv() {
            if let Err(error) = result {
                self.link_error = Some(format!("{label}: {error}"));
            }
        }
        self.shortcuts(ui.ctx());
        self.appbar(ui);
        self.statusbar(ui);
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(ribbon::CANVAS))
            .show(ui, |ui| {
                let mut scene = ui.max_rect().shrink(8.0);
                let ribbon_bottom = self.floating_ribbon(ui.ctx(), scene);
                scene.min.y = (ribbon_bottom + 8.0).clamp(scene.top(), scene.bottom());
                if scene.height() > 0.0 {
                    self.work_surface(ui, scene);
                }
            });
        if let Some(prefs) = self.settings.show(ui.ctx()) {
            self.actual_size = prefs.actual_pixels;
            self.invert_preview = prefs.positive_preview;
            self.sync_preview(ui.ctx());
        }
    }
}

fn copy_tiff(source: &Path, destination: &Path) -> io::Result<()> {
    let directory = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    let mut input = std::fs::File::open(source)?;
    io::copy(&mut input, &mut temporary)?;
    temporary.as_file().sync_all()?;
    temporary
        .persist_noclobber(destination)
        .map_err(|error| error.error)?;
    Ok(())
}
