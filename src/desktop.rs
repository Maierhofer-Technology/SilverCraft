use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, RichText, Stroke, TextureHandle, Ui, pos2, vec2,
};
use reflecta_rps10m::calibration::ShadingCalibration;
use reflecta_rps10m::film_nudge::{MAX_NUDGE_STEPS, NOMINAL_STEP_MM};
use scanner_interface::{RawFrame, replay_frame};
use silvercraft::{
    FilmDirection, FocusReport, NudgeReport, ScanFocusReport, ScannerCandidate, export_replay,
    open_rgb16_tiff_with_shading, scanner_candidates,
};
use std::{
    io,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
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
}

const ORANGE: Color32 = Color32::from_rgb(248, 151, 77);
const PANEL: Color32 = Color32::from_rgb(39, 42, 45);
const BED: Color32 = Color32::from_rgb(23, 25, 27);
const MUTED: Color32 = Color32::from_rgb(172, 178, 181);

pub fn launch(paths: Vec<PathBuf>) -> eframe::Result {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"))
        .expect("the bundled SilverCraft icon must be a PNG");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1160.0, 740.0])
            .with_min_inner_size([780.0, 530.0])
            .with_icon(icon),
        ..Default::default()
    };
    eframe::run_native(
        "SilverCraft",
        options,
        Box::new(move |cc| Ok(Box::new(Workspace::new(&cc.egui_ctx, paths)))),
    )
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Capture,
    PositionFocus,
    Inspect,
    Export,
}

struct Workspace {
    frame: RawFrame,
    shading: Option<ShadingCalibration>,
    files: Vec<PathBuf>,
    selected: Option<usize>,
    operation: Option<Receiver<io::Result<Operation>>>,
    texture: TextureHandle,
    histogram: [[usize; 64]; 3],
    candidates: Result<Vec<ScannerCandidate>, String>,
    tab: Tab,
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
        ctx.set_theme(egui::Theme::Dark);
        ctx.global_style_mut(|style| {
            style.visuals.panel_fill = PANEL;
            style.visuals.selection.bg_fill = Color32::from_rgb(105, 61, 36);
            style.visuals.selection.stroke = Stroke::new(1.0, ORANGE);
            style.spacing.button_padding = vec2(12.0, 5.0);
        });
        let frame = replay_frame();
        let (texture, histogram) = Self::texture(ctx, &frame, false, None);
        let mut workspace = Self {
            files: Vec::new(),
            selected: None,
            operation: None,
            frame,
            shading: None,
            texture,
            histogram,
            candidates: scanner_candidates().map_err(|e| e.to_string()),
            tab: Tab::Capture,
            invert_preview: false,
            actual_size: false,
            focus_input: 1,
            scan_focus: None,
            reported_focus: None,
            nudge_steps: 1,
            status: "Synthetic replay loaded".into(),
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
                self.invert_preview = true;
                (self.texture, self.histogram) =
                    Self::texture(ctx, &self.frame, true, self.shading.as_ref());
                self.status = format!("Opened {}", path.display());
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
            Err(error) => {
                self.reported_focus = None;
                self.status = format!("Scanner: {error}");
            }
        }
    }

    fn scan_focus_label(&self) -> String {
        self.scan_focus.map_or_else(
            || "Profile focus 1".into(),
            |value| format!("Manual focus {value}"),
        )
    }

    fn position_and_focus(&mut self, ui: &mut Ui) {
        ui.add_enabled_ui(self.operation.is_none(), |ui| {
            ui.horizontal_wrapped(|ui| {
                for (label, direction) in [
                    ("Previous frame", FilmDirection::Previous),
                    ("Next frame", FilmDirection::Next),
                ] {
                    if ribbon_button(ui, Glyph::Film, label).clicked() {
                        self.start_operation(ui.ctx(), "Moving the film…", move || {
                            silvercraft::move_rps10m(direction).map(Operation::Moved)
                        });
                    }
                }
                ui.separator();
                ui.weak("Fine steps");
                ui.add_sized(
                    vec2(56.0, 32.0),
                    egui::DragValue::new(&mut self.nudge_steps).range(1..=MAX_NUDGE_STEPS),
                )
                .on_hover_text("Motor steps per fine-positioning request");
                ui.weak(format!(
                    "{:.3} mm nominal",
                    f64::from(self.nudge_steps) * NOMINAL_STEP_MM
                ))
                .on_hover_text("Check clearance at the loaded strip's ends before moving");
                for (label, direction) in [
                    ("Nudge back", FilmDirection::Previous),
                    ("Nudge forward", FilmDirection::Next),
                ] {
                    if ribbon_button(ui, Glyph::Film, label).clicked() {
                        let steps = self.nudge_steps;
                        self.start_operation(ui.ctx(), "Fine-positioning the film…", move || {
                            silvercraft::nudge_rps10m_steps(direction, steps).map(Operation::Nudged)
                        });
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.weak("Focus");
                if ribbon_button(ui, Glyph::Refresh, "Read focus").clicked() {
                    self.start_operation(ui.ctx(), "Reading focus…", || {
                        silvercraft::focus_rps10m(None).map(|report| Operation::Focus {
                            report,
                            requested: None,
                        })
                    });
                }
                ui.add_sized(
                    vec2(56.0, 32.0),
                    egui::DragValue::new(&mut self.focus_input).range(1..=30),
                )
                .on_hover_text("Manual focus position from 1 to 30");
                if ribbon_button(ui, Glyph::Focus, "Set focus")
                    .on_hover_text("Apply the value and use it for the next scan")
                    .clicked()
                {
                    let requested = Some(self.focus_input);
                    self.start_operation(ui.ctx(), "Setting manual focus…", move || {
                        silvercraft::focus_rps10m(requested)
                            .map(|report| Operation::Focus { report, requested })
                    });
                }
                if ui
                    .add_enabled(
                        self.scan_focus.is_some(),
                        egui::Button::new("Use profile").min_size(vec2(0.0, 32.0)),
                    )
                    .on_hover_text("Use profile focus 1 when scanning")
                    .clicked()
                {
                    self.scan_focus = None;
                    self.status = "Next scan will use profile focus 1".into();
                }
                ui.separator();
                if let Some(focus) = self.reported_focus {
                    ui.label(format!("Reported {focus}"));
                }
                ui.label(format!("Next scan · {}", self.scan_focus_label()));
            });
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

    fn ribbon(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("SilverCraft").strong().size(21.0));
            ui.add_space(16.0);
            for (tab, name) in [
                (Tab::Capture, "Capture"),
                (Tab::PositionFocus, "Position & focus"),
                (Tab::Inspect, "Inspect"),
                (Tab::Export, "Export"),
            ] {
                ui.selectable_value(&mut self.tab, tab, name);
            }
        });
        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);
        if self.tab == Tab::PositionFocus {
            self.position_and_focus(ui);
            return;
        }
        ui.horizontal(|ui| match self.tab {
            Tab::Capture => {
                if ribbon_button(ui, Glyph::Refresh, "Refresh USB").clicked() {
                    self.candidates = scanner_candidates().map_err(|e| e.to_string());
                    self.status = if self.candidates.is_ok() {
                        "USB discovery finished"
                    } else {
                        "USB discovery failed"
                    }
                    .into();
                }
                ui.separator();
                ui.add_enabled_ui(self.operation.is_none(), |ui| {
                    if ribbon_button(ui, Glyph::Film, "Scan current frame…").clicked()
                        && let Some(path) = rfd::FileDialog::new()
                            .set_title("Save current film frame at 1250 ppi")
                            .add_filter("16-bit RGB TIFF", &["tif", "tiff"])
                            .set_file_name("film-frame.tif")
                            .save_file()
                    {
                        let focus = self.scan_focus;
                        self.start_operation(
                            ui.ctx(),
                            &format!("Scanning at 1250 ppi · {}…", self.scan_focus_label()),
                            move || {
                                let report = silvercraft::scan_rps10m_with_focus(&path, focus)?;
                                Ok(Operation::Saved {
                                    path,
                                    focus: report.focus,
                                })
                            },
                        );
                    }
                    ui.weak(self.scan_focus_label());
                });
                if ribbon_button(ui, Glyph::Film, "Open TIFFs…").clicked()
                    && let Some(paths) = rfd::FileDialog::new()
                        .add_filter("16-bit RGB TIFF", &["tif", "tiff"])
                        .pick_files()
                {
                    self.add_files(ui.ctx(), paths);
                }
            }
            Tab::PositionFocus => {}
            Tab::Inspect => {
                ui.selectable_value(&mut self.actual_size, false, "Fit frame");
                ui.selectable_value(&mut self.actual_size, true, "Actual pixels");
                ui.separator();
                if ui
                    .checkbox(&mut self.invert_preview, "Negative to positive")
                    .changed()
                {
                    (self.texture, self.histogram) = Self::texture(
                        ui.ctx(),
                        &self.frame,
                        self.invert_preview,
                        self.shading.as_ref(),
                    );
                }
            }
            Tab::Export => {
                if ribbon_button(ui, Glyph::Save, "Save RGB16 TIFF…").clicked() {
                    self.export();
                }
                ui.separator();
                ui.weak("Full-resolution RGB16 samples");
            }
        });
    }

    fn sources(&mut self, ui: &mut Ui) {
        section(ui, "Frames");
        for index in 0..self.files.len() {
            let path = &self.files[index];
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if ui
                .selectable_label(self.selected == Some(index), &*name)
                .on_hover_text(path.display().to_string())
                .clicked()
            {
                self.open_file(ui.ctx(), index);
            }
        }
        if ui
            .selectable_label(self.selected.is_none(), "Synthetic replay")
            .clicked()
        {
            self.selected = None;
            self.frame = replay_frame();
            self.shading = None;
            (self.texture, self.histogram) =
                Self::texture(ui.ctx(), &self.frame, self.invert_preview, None);
            self.status = "Synthetic replay loaded".into();
        }
        ui.add_space(18.0);
        ui.separator();
        section(ui, "USB scanners");
        match &self.candidates {
            Ok(candidates) if candidates.is_empty() => {
                ui.weak("No supported USB families detected.");
            }
            Ok(candidates) => {
                for device in candidates {
                    ui.label(
                        RichText::new(device.product_name.as_deref().unwrap_or(device.family))
                            .strong(),
                    );
                    if device.product_name.is_some() {
                        ui.small(format!("{} candidate", device.family));
                    } else {
                        ui.small("USB family candidate");
                    }
                    ui.monospace(&device.usb_id);
                    ui.small(if device.capture_requires_identification {
                        "1250 ppi · identify on use"
                    } else {
                        "Discovery only"
                    });
                    ui.add_space(8.0);
                }
            }
            Err(error) => {
                ui.colored_label(ORANGE, format!("USB discovery failed: {error}"));
            }
        }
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
            ui.small(RichText::new(name).color(MUTED));
            ui.label(value);
            ui.add_space(9.0);
        }
        ui.separator();
        section(ui, "Sample histogram");
        let (response, painter) =
            ui.allocate_painter(vec2(ui.available_width(), 64.0), egui::Sense::hover());
        let rect = response.rect;
        painter.rect_filled(rect, 3, BED);
        let peak = *self.histogram.iter().flatten().max().unwrap_or(&1) as f32;
        let colors = [
            Color32::from_rgb(234, 117, 98),
            Color32::from_rgb(143, 191, 142),
            Color32::from_rgb(136, 166, 218),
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
                Color32::WHITE,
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
            MUTED,
        );
    }
}

#[derive(Clone, Copy)]
enum Glyph {
    Refresh,
    Film,
    Focus,
    Save,
}

/// The leading pictogram and label form one native egui button and hit target.
fn ribbon_button(ui: &mut Ui, glyph: Glyph, label: &str) -> egui::Response {
    let id = ui.make_persistent_id(("ribbon glyph", label));
    let icon = egui::Atom::custom(id, vec2(20.0, 20.0));
    let response = egui::Button::new((icon, label))
        .min_size(vec2(0.0, 32.0))
        .atom_ui(ui);
    let Some(rect) = response.rect(id) else {
        return response.response;
    };
    let center = rect.center();
    let painter = ui.painter();
    let pen = Stroke::new(1.6, ORANGE);
    let stroke = |points: &[(f32, f32)]| {
        let points = points.iter().map(|(x, y)| center + vec2(*x, *y)).collect();
        painter.add(egui::Shape::line(points, pen));
    };
    match glyph {
        Glyph::Refresh => {
            let arc = (0..=20)
                .map(|i| {
                    let angle = -0.75 + i as f32 * 0.26;
                    center + 6.0 * vec2(angle.cos(), angle.sin())
                })
                .collect();
            painter.add(egui::Shape::line(arc, pen));
            stroke(&[(0.0, -7.0), (5.0, -4.0), (5.0, -9.0)]);
        }
        Glyph::Film => {
            painter.rect_stroke(
                Rect::from_center_size(center, vec2(17.0, 13.0)),
                2,
                pen,
                egui::StrokeKind::Inside,
            );
            for x in [-5.0, 0.0, 5.0] {
                for y in [-4.0, 4.0] {
                    painter.circle_filled(center + vec2(x, y), 1.0, ORANGE);
                }
            }
        }
        Glyph::Focus => {
            painter.circle_stroke(center, 5.0, pen);
            stroke(&[(-9.0, 0.0), (-5.0, 0.0)]);
            stroke(&[(5.0, 0.0), (9.0, 0.0)]);
            stroke(&[(0.0, -9.0), (0.0, -5.0)]);
            stroke(&[(0.0, 5.0), (0.0, 9.0)]);
        }
        Glyph::Save => {
            stroke(&[(-7.0, 1.0), (-7.0, 6.0), (7.0, 6.0), (7.0, 1.0)]);
            stroke(&[(0.0, -8.0), (0.0, 2.0)]);
            stroke(&[(-4.0, -2.0), (0.0, 2.0), (4.0, -2.0)]);
        }
    }
    response.response
}

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(title).strong().size(15.0));
    ui.add_space(8.0);
}

impl eframe::App for Workspace {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.poll_operation(ui.ctx());
        let panel = egui::Frame::new().fill(PANEL).inner_margin(12);
        let ribbon_height = if self.tab == Tab::PositionFocus {
            176.0
        } else {
            104.0
        };
        egui::Panel::top("ribbon")
            .exact_size(ribbon_height)
            .frame(panel)
            .show(ui, |ui| self.ribbon(ui));
        egui::Panel::bottom("status")
            .frame(egui::Frame::new().fill(PANEL).inner_margin(7))
            .show(ui, |ui| {
                ui.label(&self.status);
            });
        egui::Panel::left("sources")
            .resizable(true)
            .default_size(190.0)
            .size_range(155.0..=260.0)
            .frame(panel)
            .show(ui, |ui| self.sources(ui));
        egui::Panel::right("inspector")
            .resizable(true)
            .default_size(192.0)
            .size_range(160.0..=260.0)
            .frame(panel)
            .show(ui, |ui| self.inspector(ui));
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BED))
            .show(ui, |ui| self.preview(ui));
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
