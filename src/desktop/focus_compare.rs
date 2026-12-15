//! A and B are separate RGB archives. Only the comparison view shares a viewport.
use super::{
    Carrier, FrameSource, Icon, Operation, ScanArea, ScanFocusReport, ScanOptions,
    ScannerSelection, Workspace, display_name, egui, naming, ribbon, theme,
};
use egui::{Color32, Rect, TextureHandle, Ui, Vec2, pos2, vec2};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

const SIDES: [&str; 2] = ["A", "B"];
const STRIP_5000_FOCUS: [u8; 2] = [1, 8];

fn strip_supported(ppi: u32, high_resolution: Option<[u8; 2]>) -> bool {
    ppi == 1250 || (ppi == 5000 && high_resolution == Some(STRIP_5000_FOCUS))
}

fn strip_values(ppi: u32, first: u8) -> [Setting; 2] {
    let first = first.clamp(1, 30);
    let values = if ppi == 5000 {
        let mut positions = STRIP_5000_FOCUS;
        if first == positions[1] {
            positions.reverse();
        }
        positions
    } else {
        [first, if first == 30 { 29 } else { first + 1 }]
    };
    values.map(|focus| Setting::FilmStrip { focus })
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "medium", rename_all = "snake_case", deny_unknown_fields)]
enum Setting {
    FilmStrip { focus: u8 },
    EpsonHolder { height_note: String },
}

impl Setting {
    fn focus(&self) -> Option<u8> {
        match self {
            Self::FilmStrip { focus } => Some(*focus),
            Self::EpsonHolder { .. } => None,
        }
    }

    fn valid(&self, carrier: Carrier) -> bool {
        match (self, carrier) {
            (Self::FilmStrip { focus }, Carrier::FilmStrip) => (1..=30).contains(focus),
            (Self::EpsonHolder { height_note }, Carrier::EpsonHolder) => {
                !height_note.trim().is_empty()
                    && height_note.chars().count() <= 48
                    && !height_note.contains(char::is_control)
            }
            _ => false,
        }
    }

    fn label(&self) -> String {
        match self {
            Self::FilmStrip { focus } => format!("Focus {focus}"),
            Self::EpsonHolder { height_note } => format!("Manual height · {height_note}"),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Session {
    folder: PathBuf,
    preference: PathBuf,
    location: String,
    driver: String,
    carrier: Carrier,
    ppi: u32,
    area: Option<ScanArea>,
}

impl Session {
    fn accepts(&self, value: &Setting) -> bool {
        value.valid(self.carrier)
            && (self.ppi != 5000 || value.focus().is_some_and(|f| STRIP_5000_FOCUS.contains(&f)))
    }

    fn save_choice(self, chosen: Setting, previous: Option<&Setting>) -> io::Result<Operation> {
        self.save(&chosen, previous)?;
        Ok(Operation::FocusCompared(Box::new(ResultFrame(
            self,
            Outcome::Saved(chosen),
        ))))
    }

    fn options(&self, area: Option<ScanArea>) -> ScanOptions {
        ScanOptions {
            resolution_ppi: self.ppi,
            area,
            ..ScanOptions::default()
        }
    }

    fn read(&self) -> io::Result<Option<Setting>> {
        let metadata = match self.preference.symlink_metadata() {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if !metadata.is_file() || metadata.len() > 1024 {
            return Err(io::Error::other("Invalid focus settings file."));
        }
        let value: Setting =
            toml::from_str(&fs::read_to_string(&self.preference)?).map_err(io::Error::other)?;
        if !value.valid(self.carrier) {
            return Err(io::Error::other("Invalid focus setting for this medium."));
        }
        Ok(Some(value))
    }

    fn save(&self, value: &Setting, previous: Option<&Setting>) -> io::Result<()> {
        if !self.accepts(value) || self.read()?.as_ref() != previous {
            return Err(io::Error::other(
                "Focus settings changed. Reopen the comparison.",
            ));
        }
        let mut file = tempfile::NamedTempFile::new_in(&self.folder)?;
        file.write_all(toml::to_string(value).map_err(io::Error::other)?.as_bytes())?;
        file.as_file().sync_all()?;
        if previous.is_none() {
            file.persist_noclobber(&self.preference)
        } else {
            file.persist(&self.preference)
        }
        .map_err(|error| error.error)?;
        Ok(())
    }
}

// Return the post-scan reading for display only. It never replaces the request.
fn verify_focus(
    ppi: u32,
    requested: Option<u8>,
    report: Option<&ScanFocusReport>,
) -> io::Result<Option<u8>> {
    match (requested, report) {
        (None, None) => Ok(None),
        (Some(value), Some(report))
            if (1..=30).contains(&value)
                && (ppi == 1250 || (ppi == 5000 && STRIP_5000_FOCUS.contains(&value)))
                && report.requested == value
                && report.before_scan == value
                && report.same_strip_index
                && report.warning.is_none() =>
        {
            match report.after_scan {
                Some(n) if n == value && report.matched_before_and_after => Ok(Some(n)),
                // A zero after the measured scan is never used as a setting.
                Some(0)
                    if matches!((ppi, value), (1250, 1) | (5000, 1 | 8))
                        && !report.matched_before_and_after =>
                {
                    Ok(Some(0))
                }
                _ => Err(io::Error::other(
                    "Unexpected or missing post-scan focus reading.",
                )),
            }
        }
        (_, Some(report)) => Err(io::Error::other(format!(
            "Focus unverified · requested {}, before {}, after {}. {}",
            report.requested,
            report.before_scan,
            report
                .after_scan
                .map_or_else(|| "unknown".into(), |v| v.to_string()),
            report
                .warning
                .as_deref()
                .unwrap_or("Check the film position.")
        ))),
        _ => Err(io::Error::other("Missing focus report. Check the scanner.")),
    }
}

struct Sample {
    name: String,
    requested: Setting,
    after: Option<u8>,
    size: [usize; 2],
    rgb: Vec<[u8; 3]>,
    visible: Option<([usize; 4], TextureHandle)>,
}

impl Sample {
    fn open(
        path: &Path,
        ppi: u32,
        requested: Setting,
        report: silvercraft::ExportReport,
    ) -> io::Result<Self> {
        let after = verify_focus(ppi, requested.focus(), report.focus.as_ref())?;
        let frame = silvercraft::open_rgb16_tiff(path)?;
        if report.physical_size.map(|size| size.resolution_ppi) != Some(ppi)
            || (frame.width(), frame.height()) != (report.width, report.height)
            || frame.infrared_samples().is_some()
            || frame.samples().len() != report.verified_rgb_samples
        {
            return Err(io::Error::other(
                "The saved image does not match the RGB16 capture.",
            ));
        }
        // Same fixed transfer curve for both sides, with no per-frame level adjustment.
        let lut: Vec<u8> = (0..=u16::MAX)
            .map(|s| ((f32::from(s) / 65535.).sqrt() * 255.).round() as u8)
            .collect();
        let rgb = frame
            .samples()
            .as_chunks::<3>()
            .0
            .iter()
            .map(|px| px.map(|v| lut[usize::from(v)]))
            .collect();
        Ok(Self {
            name: display_name(path).to_owned(),
            requested,
            after,
            size: [frame.width() as usize, frame.height() as usize],
            rgb,
            visible: None,
        })
    }

    // Only upload visible native pixels, even for an Epson image wider than the GPU limit.
    fn paint(&mut self, ui: &Ui, rect: Rect, scale: f32, pan: &mut Vec2) {
        let [w, h] = self.size;
        let limit = ui.ctx().input(|i| i.max_texture_side).max(1);
        let axis = |n: usize, available: f32, delta: &mut f32| {
            let count = ((available / scale).floor() as usize).clamp(1, n.min(limit));
            let range = (n - count) as f32 * 0.5;
            *delta = delta.clamp(-range, range);
            ((range + *delta).round() as usize, count)
        };
        let (x, width) = axis(w, rect.width(), &mut pan.x);
        let (y, height) = axis(h, rect.height(), &mut pan.y);
        let key = [x, y, width, height];
        if self.visible.as_ref().is_none_or(|(old, _)| old != &key) {
            let mut pixels = Vec::with_capacity(width * height);
            for row in y..y + height {
                let start = row * w + x;
                pixels.extend(
                    self.rgb[start..start + width]
                        .iter()
                        .map(|&[r, g, b]| Color32::from_rgb(r, g, b)),
                );
            }
            let image = egui::ColorImage::new([width, height], pixels);
            self.visible = Some((
                key,
                ui.ctx()
                    .load_texture("focus-detail", image, egui::TextureOptions::NEAREST),
            ));
        }
        let size = vec2(width as f32, height as f32) * scale;
        let ppp = ui.ctx().pixels_per_point();
        let origin = ((rect.center() - size * 0.5).to_vec2() * ppp).round() / ppp;
        if let Some((_, texture)) = &self.visible {
            ui.painter_at(rect).image(
                texture.id(),
                Rect::from_min_size(origin.to_pos2(), size),
                Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
                Color32::WHITE,
            );
        }
    }
}

enum Outcome {
    Loaded(Option<Setting>),
    Scanned(usize, PathBuf, io::Result<Sample>),
    Saved(Setting),
}

pub(super) struct ResultFrame(Session, Outcome);

pub(super) struct Dialog {
    session: Session,
    // The pair starts at the project crop and can override it locally.
    area: Option<ScanArea>,
    picker: Option<Picker>,
    values: [Setting; 2],
    previous: Option<Setting>,
    samples: [Option<Sample>; 2],
    zoom: u8,
    pan: Vec2,
}

enum Action {
    Scan(usize),
    Use(usize),
    Crop,
    Close,
}

// Physical coordinates are relative to the selected capture field, in µm.
struct Field {
    bounds: [u32; 2],
    preview_size: [u32; 2],
    origin: Vec2,
    span: Vec2,
}

impl Field {
    fn new(carrier: Carrier, ppi: u32) -> Option<Self> {
        let (width, height, preview_size, offset, pitch) = match carrier {
            Carrier::FilmStrip if matches!(ppi, 1250 | 5000) => {
                let (w, h) = reflecta_rps10m::controls::geometry(ppi).ok()?;
                // The preview always averages four native 1,250 ppi samples per axis.
                // Never stretch the preview coordinates to the extra 5,000 ppi column.
                let (pw, ph) = reflecta_rps10m::controls::geometry(1250).ok()?;
                (
                    w,
                    h,
                    [pw.div_ceil(4), ph.div_ceil(4)],
                    Vec2::ZERO,
                    4. / 1250.,
                )
            }
            Carrier::EpsonHolder => {
                let g = epson_v850::holder_geometry(ppi).ok()?;
                match epson_v850::holder_field(ppi).ok()? {
                    epson_v850::HolderField::Center35mm => {
                        let r = epson_v850::CENTER_35MM_ON_300PPI;
                        (
                            g.width,
                            g.height,
                            [r.width, r.height],
                            Vec2::ZERO,
                            1. / 300.,
                        )
                    }
                    epson_v850::HolderField::Standard => {
                        let r = epson_v850::HOLDER_150PPI;
                        // The preview starts one 300 ppi pixel farther right.
                        let shift = vec2(r.x as f32, r.y as f32) / 150.
                            - vec2(g.x as f32, g.y as f32) / ppi as f32;
                        (g.width, g.height, [r.width, r.height], shift, 1. / 150.)
                    }
                    _ => return None,
                }
            }
            _ => return None,
        };
        Some(Self {
            bounds: [width, height].map(|px| px * 25_400 / ppi),
            preview_size,
            origin: offset * 25_400.,
            span: vec2(preview_size[0] as f32, preview_size[1] as f32) * (pitch * 25_400.),
        })
    }

    fn at(&self, uv: Vec2) -> ScanArea {
        self.around(self.origin + self.span * uv)
    }

    fn around(&self, point: Vec2) -> ScanArea {
        let offset = |n: f32, bound: u32| ((n - 1500.).round() as u32).min(bound - 3000);
        ScanArea {
            x_um: offset(point.x, self.bounds[0]),
            y_um: offset(point.y, self.bounds[1]),
            width_um: 3000,
            height_um: 3000,
        }
    }

    fn contains(&self, area: ScanArea) -> bool {
        area.width_um > 0
            && area.height_um > 0
            && area
                .x_um
                .checked_add(area.width_um)
                .is_some_and(|x| x <= self.bounds[0])
            && area
                .y_um
                .checked_add(area.height_um)
                .is_some_and(|y| y <= self.bounds[1])
    }
}

struct Picker {
    field: Field,
    texture: Option<TextureHandle>,
    draft: Option<ScanArea>,
}

impl Picker {
    fn new(session: &Session, tab: &Workspace, draft: Option<ScanArea>) -> Option<Self> {
        let field = Field::new(session.carrier, session.ppi)?;
        let compatible = matches!(tab.source, FrameSource::Preview)
            && tab.frame_carrier == Some(session.carrier)
            && [tab.frame.width(), tab.frame.height()] == field.preview_size
            && tab.texture.size() == field.preview_size.map(|n| n as usize);
        Some(Self {
            field,
            texture: compatible.then(|| tab.texture.clone()),
            draft,
        })
    }

    fn preview(&mut self, ui: &mut Ui, height: f32) {
        let Some(texture) = &self.texture else {
            ui.small("For point selection, run Preview scan in Position & focus first.");
            return;
        };
        ui.small("Click a detail to center a 3 × 3 mm area. Near an edge the box stays inside the field.");
        let size = texture.size_vec2();
        let scale = (ui.available_width() / size.x).min(height / size.y);
        let (rect, response) = ui.allocate_exact_size(size * scale, egui::Sense::click());
        ui.painter().image(
            texture.id(),
            rect,
            Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
            Color32::WHITE,
        );
        if response
            .on_hover_cursor(egui::CursorIcon::Crosshair)
            .clicked()
            && let Some(point) = ui.input(|input| input.pointer.interact_pos())
            && rect.contains(point)
        {
            self.draft = Some(self.field.at((point - rect.min) / rect.size()));
        }
        if let Some(area) = self.draft.filter(|a| self.field.contains(*a)) {
            let scale = rect.size() / self.field.span;
            let origin =
                rect.min + (vec2(area.x_um as f32, area.y_um as f32) - self.field.origin) * scale;
            let size = vec2(area.width_um as f32, area.height_um as f32) * scale;
            let selection = Rect::from_min_size(origin, size).intersect(rect);
            if !selection.is_positive() {
                return;
            }
            for (width, color) in [(3., Color32::BLACK), (1.5, ribbon::ORANGE)] {
                ui.painter()
                    .rect_stroke(selection, 0, (width, color), egui::StrokeKind::Inside);
            }
        }
    }

    fn show(&mut self, ctx: &egui::Context, project: Option<ScanArea>) -> Option<bool> {
        let screen = ctx.content_rect().size();
        let mut decision = None;
        let modal = egui::Modal::new(egui::Id::new("focus-area")).show(ctx, |ui| {
            ui.set_width((screen.x - 56.).clamp(280., 760.));
            ui.heading("Comparison area");
            let valid = egui::ScrollArea::vertical().max_height((screen.y - 145.).max(95.))
                .auto_shrink([false, true]).show(ui, |ui| {
                    ui.label("The scanner exposes the full field. Only the two test TIFFs use this software crop.");
                    ui.vertical_centered(|ui| self.preview(ui, (screen.y - 320.).clamp(110., 520.)));
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Center 3 × 3 mm").clicked() {
                            let [w, h] = self.field.bounds;
                            self.draft = Some(self.field.around(vec2(w as f32, h as f32) * 0.5));
                        }
                        if ui.button("Full field").clicked() { self.draft = None; }
                        if project.is_some() && ui.button("Project crop").clicked() { self.draft = project; }
                    });
                    let Some(area) = &mut self.draft else { ui.small("Full field selected"); return true };
                    ui.horizontal_wrapped(|ui| {
                        for (label, value) in [("X", &mut area.x_um), ("Y", &mut area.y_um),
                            ("Width", &mut area.width_um), ("Height", &mut area.height_um)] {
                            ui.label(label);
                            let mut mm = f64::from(*value) / 1000.;
                            if ui.add(egui::DragValue::new(&mut mm).range(0.0..=300.0)
                                .speed(0.05).fixed_decimals(3).suffix(" mm")).changed() {
                                *value = (mm * 1000.).round() as u32;
                            }
                        }
                    });
                    let valid = self.field.contains(*area);
                    if !valid { ui.colored_label(theme::palette(ui).error, "Choose an area inside the capture field."); }
                    valid
                }).inner;
            ui.small("Changing the area clears both views. Saved TIFFs and the project crop stay unchanged.");
            ui.horizontal(|ui| {
                if ui.add_enabled(valid, egui::Button::new("Use area")).clicked() { decision = Some(true); }
                if ui.button("Cancel").clicked() { decision = Some(false); }
            });
        });
        decision.or_else(|| modal.should_close().then_some(false))
    }
}

impl Dialog {
    fn set_area(&mut self, area: Option<ScanArea>) {
        if self.area != area {
            self.area = area;
            self.samples = [None, None];
            self.pan = Vec2::ZERO;
        }
    }

    fn side(&mut self, ui: &mut Ui, index: usize) -> bool {
        let side = SIDES[index];
        let changed = ui
            .horizontal_wrapped(|ui| {
                ui.strong(side);
                match &mut self.values[index] {
                    Setting::FilmStrip { focus } if self.session.ppi == 5000 => {
                        ui.label("Focus");
                        let before = *focus;
                        for value in STRIP_5000_FOCUS {
                            ui.selectable_value(focus, value, value.to_string());
                        }
                        *focus != before
                    }
                    Setting::FilmStrip { focus } => {
                        let label = ui.label("Focus");
                        ui.spacing_mut().slider_width =
                            (ui.available_width() - 70.).clamp(52., 295.);
                        ui.add(egui::Slider::new(focus, 1..=30).integer().show_value(true))
                            .labelled_by(label.id)
                            .on_hover_text(
                                "Drag the slider or click the number to type a focus position.",
                            )
                            .changed()
                    }
                    Setting::EpsonHolder { height_note } => {
                        let label = ui.label("Height note");
                        ui.add(
                            egui::TextEdit::singleline(height_note)
                                .hint_text("Holder marking")
                                .char_limit(48)
                                .desired_width(ui.available_width().max(64.)),
                        )
                        .labelled_by(label.id)
                        .changed()
                    }
                }
            })
            .inner;
        // An edited number can never relabel an existing image.
        if changed {
            self.samples[index] = None;
        }
        let scan = ui
            .horizontal_wrapped(|ui| {
                let scan = ui
                    .add_enabled(
                        self.session.accepts(&self.values[index]),
                        egui::Button::new(format!("Scan {side}")),
                    )
                    .clicked();
                if let Some(sample) = &self.samples[index]
                    && sample.after != Some(0)
                {
                    let detail = sample.requested.focus().map_or_else(
                        || sample.requested.label(),
                        |n| format!("Verified · before {n} / after {n}"),
                    );
                    ui.add(egui::Label::new(detail).truncate())
                        .on_hover_text(format!(
                            "{} · {} × {} px",
                            sample.name, sample.size[0], sample.size[1]
                        ));
                }
                scan
            })
            .inner;
        if let Some(sample) = &self.samples[index]
            && sample.after == Some(0)
            && let Some(n) = sample.requested.focus()
        {
            ui.colored_label(
                theme::palette(ui).accent,
                format!(
                    "Readback {n} before scan, 0 afterward. Focus during exposure unconfirmed."
                ),
            );
        }
        scan
    }

    fn show(&mut self, ctx: &egui::Context, busy: bool, status: &str) -> Option<Action> {
        if let Some(mut picker) = self.picker.take() {
            match picker.show(ctx, self.session.area) {
                Some(true) => self.set_area(picker.draft),
                Some(false) => {}
                None => self.picker = Some(picker),
            }
            return None;
        }
        let screen = ctx.content_rect().size();
        let frame = egui::Frame::window(&ctx.global_style())
            .corner_radius(10)
            .inner_margin(14);
        let mut action = None;
        let modal = egui::Modal::new(egui::Id::new("compare-focus")).frame(frame).show(ctx, |ui| {
            ui.set_width((screen.x - 54.).clamp(285., 1140.));
            let strip = self.session.carrier == Carrier::FilmStrip;
            ui.horizontal_wrapped(|ui| {
                ui.heading("Compare focus");
                ui.strong(format!("{} ppi · RGB16", self.session.ppi));
                if let Some(area) = self.area {
                    let mm = |v| f64::from(v) / 1000.;
                    ui.label(format!("{:.3} × {:.3} mm · X {:.3} / Y {:.3} mm",
                        mm(area.width_um), mm(area.height_um), mm(area.x_um), mm(area.y_um)));
                } else if strip {
                    ui.label("Full strip frame");
                } else if let Ok(field) = epson_v850::holder_field(self.session.ppi) {
                    ui.label(field.label());
                }
            });
            ui.separator();
            egui::ScrollArea::vertical().id_salt("focus-scans")
                .max_height((screen.y - 154.).max(95.)).auto_shrink([false, true])
                .show(ui, |ui| {
                    if strip && self.session.ppi == 5000 {
                        ui.strong("Keep the strip in place. Only focus 1 and 8 are available.");
                        ui.label("Allow several minutes per scan. Even with a crop, each exposure reads the full 7,101 × 4,784 frame and needs over 200 MB of memory. A full TIFF also takes over 200 MB on disk.");
                    } else if strip {
                        ui.label("Keep the strip in place. Choose two relative focus positions from 1 to 30.");
                    } else {
                        ui.label("Adjust the holder by hand before each scan. Record the marking you see. SilverCraft cannot set or verify the height.");
                    }
                    if self.area.is_some() {
                        ui.small("Software crop · The scanner exposes the full field. SilverCraft crops the image before saving.");
                    }
                    if let Some(saved) = &self.previous {
                        let qualifier = if self.session.accepts(saved) { "" } else { " · unavailable at this resolution" };
                        ui.small(format!("Project choice · {}{qualifier}", saved.label()));
                    }
                    ui.add_enabled_ui(!busy, |ui| {
                        ui.columns(2, |columns| {
                            for (i, ui) in columns.iter_mut().enumerate() {
                                if self.side(ui, i) {
                                    action = Some(Action::Scan(i));
                                }
                            }
                        });
                    });
                    self.canvas(ui, (screen.y - 365.).clamp(125., 620.));
                    ui.horizontal_wrapped(|ui| {
                        if busy { ui.spinner(); }
                        ui.small(status);
                    });
                });
            ui.separator();
            ui.add_enabled_ui(!busy, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let both = self.samples.iter().all(Option::is_some);
                    for (i, side) in SIDES.iter().enumerate() {
                        if ui.add_enabled(both, egui::Button::new(format!("Use {side}")))
                            .on_disabled_hover_text("Scan A and B before choosing.")
                            .on_hover_text(format!("Save in this project · {}", self.values[i].label()))
                            .clicked() {
                            action = Some(Action::Use(i));
                        }
                    }
                    if ui.button("Choose area…").on_hover_text("Choose a shared software crop for A and B. The project crop stays unchanged.").clicked() {
                        action = Some(Action::Crop);
                    }
                    if ui.button("Close").clicked() { action = Some(Action::Close); }
                });
            });
        });
        action.or_else(|| modal.should_close().then_some(Action::Close))
    }

    fn canvas(&mut self, ui: &mut Ui, height: f32) {
        ui.horizontal_wrapped(|ui| {
            for (value, label) in [(1, "1:1"), (2, "2×"), (4, "4×")] {
                ui.selectable_value(&mut self.zoom, value, label);
            }
            if ui.button("Center").clicked() {
                self.pan = Vec2::ZERO;
            }
            ui.small("Drag either image to pan both · Same display curve");
        });
        let (canvas, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::drag());
        let scale = f32::from(self.zoom) / ui.ctx().pixels_per_point();
        if response.dragged() {
            self.pan -= response.drag_delta() / scale;
        }
        let width = ((canvas.width() - ui.spacing().item_spacing.x) * 0.5).max(1.);
        let palette = theme::palette(ui);
        for (i, sample) in self.samples.iter_mut().enumerate() {
            let x = if i == 0 {
                canvas.left()
            } else {
                canvas.right() - width
            };
            let rect = Rect::from_min_size(pos2(x, canvas.top()), vec2(width, height));
            ui.painter().rect_filled(rect, 5, palette.canvas);
            if let Some(sample) = sample {
                sample.paint(ui, rect, scale, &mut self.pan);
            } else {
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    SIDES[i],
                    egui::FontId::proportional(27.),
                    palette.muted,
                );
            }
        }
    }
}

fn supported(scanner: &ScannerSelection) -> bool {
    scanner.capabilities.capture
        && match scanner.carrier {
            Carrier::FilmStrip => {
                scanner.firmware == "1.70"
                    && scanner.capabilities.manual_focus
                    && scanner.capture_resolutions().contains(&1250)
            }
            Carrier::EpsonHolder => scanner.firmware == "1.11",
            _ => false,
        }
}

fn preference_path(folder: &Path, model: &str, device: &str, medium: Carrier) -> PathBuf {
    // Keep USB addresses and device identifiers out of the filename and file.
    let hash = Sha256::digest(format!("{model}\0{device}"));
    let key = u64::from_be_bytes(hash[..8].try_into().expect("SHA256 prefix"));
    let kind = if medium == Carrier::FilmStrip {
        "strip"
    } else {
        "holder"
    };
    folder.join(format!("SilverCraft-focus-{kind}-{key:016x}.toml"))
}

impl Workspace {
    fn focus_session(&self) -> Option<Session> {
        let scanner = self.scanner.as_ref().filter(|s| supported(s))?;
        let folder = self.folder.as_ref()?;
        let options = self.scan_options();
        if self.picking_device
            || options.infrared
            || (scanner.carrier == Carrier::FilmStrip
                && !strip_supported(
                    options.resolution_ppi,
                    scanner.high_resolution_strip_focuses(),
                ))
        {
            return None;
        }
        let device = scanner
            .scan_button_preference_key()
            .unwrap_or(&scanner.location);
        Some(Session {
            folder: folder.clone(),
            preference: preference_path(folder, &scanner.model, device, scanner.carrier),
            location: scanner.location.clone(),
            driver: scanner.driver_version.clone(),
            carrier: scanner.carrier,
            ppi: options.resolution_ppi,
            area: options.area,
        })
    }

    pub(super) fn focus_compare_action(&mut self, ui: &mut Ui) {
        if !self.scanner.as_ref().is_some_and(supported) {
            return;
        }
        ui.separator();
        ribbon::group(ui, "Focus", 82., |ui| {
            let enabled = self.operation.is_none() && self.focus_session().is_some();
            if ribbon::action(ui, Icon::Focus, "Compare…", enabled, false)
                .on_hover_text("Compare two new RGB scans of the same area.")
                .on_disabled_hover_text(
                    "Choose a project folder, turn off infrared and wait for the scanner.",
                )
                .clicked()
                && let Some(session) = self.focus_session()
            {
                let values = if session.carrier == Carrier::FilmStrip {
                    strip_values(
                        session.ppi,
                        self.capture_focus().unwrap_or(self.focus_input),
                    )
                } else {
                    SIDES.map(|_| Setting::EpsonHolder {
                        height_note: String::new(),
                    })
                };
                self.focus_compare = Some(Dialog {
                    session: session.clone(),
                    area: session.area,
                    picker: None,
                    values,
                    previous: None,
                    samples: [None, None],
                    zoom: 1,
                    pan: Vec2::ZERO,
                });
                self.start_operation(ui.ctx(), "Reading focus settings…", move || {
                    let saved = session.read()?;
                    Ok(Operation::FocusCompared(Box::new(ResultFrame(
                        session,
                        Outcome::Loaded(saved),
                    ))))
                });
            }
        });
    }

    pub(super) fn finish_focus_compare(&mut self, ResultFrame(session, result): ResultFrame) {
        if self.focus_session().as_ref() != Some(&session)
            || self
                .focus_compare
                .as_ref()
                .is_none_or(|d| d.session != session)
        {
            self.status = "The project or scanner changed. Reopen the focus comparison.".into();
            return;
        }
        let Some(dialog) = &mut self.focus_compare else {
            return;
        };
        match result {
            Outcome::Loaded(value) => {
                if let Some(value) = value.as_ref().filter(|v| session.accepts(v)) {
                    if let Some(a) = value.focus() {
                        dialog.values = strip_values(session.ppi, a);
                    } else {
                        dialog.values[0] = value.clone();
                    }
                }
                dialog.previous = value;
                self.status = "Each scan saves a new RGB16 TIFF in this project.".into();
            }
            Outcome::Scanned(i, path, result) => {
                if !self.files.contains(&path) {
                    self.files.push(path.clone());
                    self.files.sort();
                }
                let name = display_name(&path);
                self.reported_focus = None;
                self.status = match result {
                    Ok(sample)
                        if dialog.samples[1 - i]
                            .as_ref()
                            .is_some_and(|s| s.size != sample.size) =>
                    {
                        format!("Saved {name}. The two image sizes differ. Check the crop.")
                    }
                    Ok(sample) => {
                        self.reported_focus = sample.after;
                        dialog.samples[i] = Some(sample);
                        format!("Saved {name}")
                    }
                    Err(error) => format!("Saved {name}. Cannot compare this scan. {error}"),
                };
            }
            Outcome::Saved(setting) => {
                self.focus_compare = None;
                self.invalidate_preview();
                self.status = match setting {
                    Setting::FilmStrip { focus } => {
                        self.folder_settings.manual_focus = Some(focus);
                        self.focus_input = focus;
                        format!("Saved focus {focus} for the next RGB strip scan.")
                    }
                    Setting::EpsonHolder { height_note } => {
                        format!("Saved height note. Set the holder by hand to {height_note}.")
                    }
                };
            }
        }
    }

    pub(super) fn show_focus_compare(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.focus_compare.take() else {
            return;
        };
        if self.focus_session().as_ref() != Some(&dialog.session) {
            return;
        }
        let busy = self.operation.is_some();
        let action = dialog.show(ctx, busy, &self.status);
        let session = dialog.session.clone();
        match action.filter(|_| !busy) {
            Some(Action::Close) => return,
            Some(Action::Crop) => {
                dialog.picker = Picker::new(&session, self, dialog.area);
            }
            Some(Action::Scan(i)) if session.accepts(&dialog.values[i]) => {
                let Some(scanner) = self.scanner.clone() else {
                    return;
                };
                let requested = dialog.values[i].clone();
                let options = session.options(dialog.area);
                let prefix = format!(
                    "{} - Focus {}",
                    self.folder_settings.filename_prefix.trim(),
                    SIDES[i]
                );
                let number = self.folder_settings.next_number;
                dialog.samples[i] = None;
                self.start_operation(
                    ctx,
                    &format!("Scanning {} at {} ppi…", SIDES[i], session.ppi),
                    move || {
                        let (file, _) =
                            naming::CapturePath::reserve(&session.folder, &prefix, number)?;
                        let report =
                            scanner.scan_with_options(&file.0, requested.focus(), options)?;
                        let sample = Sample::open(&file.0, session.ppi, requested, report);
                        let event = Outcome::Scanned(i, file.0.clone(), sample);
                        Ok(Operation::FocusCompared(Box::new(ResultFrame(
                            session, event,
                        ))))
                    },
                );
            }
            Some(Action::Use(i)) => {
                if let [Some(a), Some(b)] = &dialog.samples {
                    let chosen = [a, b][i].requested.clone();
                    let previous = dialog.previous.clone();
                    self.start_operation(ctx, "Saving the project focus choice…", move || {
                        session.save_choice(chosen, previous.as_ref())
                    });
                }
            }
            _ => {}
        }
        self.focus_compare = Some(dialog);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(folder: &Path, carrier: Carrier) -> Session {
        Session {
            folder: folder.into(),
            preference: preference_path(folder, "Synthetic", "test:1", carrier),
            location: "test:1".into(),
            driver: "test".into(),
            carrier,
            ppi: if carrier == Carrier::FilmStrip {
                1250
            } else {
                1200
            },
            area: Some(ScanArea {
                x_um: 500,
                y_um: 600,
                width_um: 2400,
                height_um: 1600,
            }),
        }
    }

    #[test]
    fn preview_coordinates_use_measured_origins_and_keep_the_whole_box_inside() {
        let standard = Field::new(Carrier::EpsonHolder, 1200).unwrap();
        let center = Field::new(Carrier::EpsonHolder, 6400).unwrap();
        let strip = Field::new(Carrier::FilmStrip, 1250).unwrap();
        assert_eq!(standard.preview_size, [416, 508]);
        assert_eq!(center.preview_size, [432, 288]);
        assert_eq!(strip.preview_size, [444, 299]);
        assert_eq!(standard.at(Vec2::splat(0.5)).x_um, 33_806);
        assert_eq!(center.at(Vec2::splat(0.5)).x_um, 16_788);
        assert!(Field::new(Carrier::MountedSlide, 1250).is_none());
        let high = Field::new(Carrier::FilmStrip, 5000).unwrap();
        assert_eq!(high.preview_size, strip.preview_size);
        assert_eq!(high.bounds, [7101 * 25400 / 5000, 4784 * 25400 / 5000]);
        for point in [vec2(0.1, 0.9), Vec2::splat(0.5), vec2(0.91, 0.26)] {
            assert_eq!(high.at(point), strip.at(point));
        }
        assert!(Field::new(Carrier::FilmStrip, 2500).is_none());
        for field in [standard, center, strip, high] {
            let first = field.at(Vec2::ZERO);
            assert_eq!((first.x_um, first.y_um), (0, 0));
            let last = field.at(Vec2::splat(1.));
            assert_eq!((last.width_um, last.height_um), (3000, 3000));
            assert_eq!([last.x_um + 3000, last.y_um + 3000], field.bounds);
            assert!(field.contains(last));
            assert!(!field.contains(ScanArea {
                width_um: 3001,
                ..last
            }));
            assert!(!field.contains(ScanArea {
                x_um: u32::MAX,
                ..first
            }));
        }
    }

    #[test]
    fn a_click_on_a_matching_preview_changes_only_the_comparison_area() {
        let ctx = egui::Context::default();
        let mut tab = Workspace::new(&ctx, super::super::settings::Preferences::default());
        let session = session(Path::new("synthetic"), Carrier::FilmStrip);
        tab.folder_settings.scan_area = session.area;
        tab.frame = std::sync::Arc::new(
            super::super::RawFrame::new(444, 299, vec![12000; 444 * 299 * 3]).unwrap(),
        );
        tab.frame_carrier = Some(Carrier::FilmStrip);
        tab.texture = ctx.load_texture(
            "synthetic",
            egui::ColorImage::filled([444, 299], Color32::GRAY),
            egui::TextureOptions::LINEAR,
        );
        tab.source = FrameSource::File("synthetic.tiff".into());
        assert!(Picker::new(&session, &tab, None).unwrap().texture.is_none());
        tab.source = FrameSource::Preview;
        let mut picker = Picker::new(&session, &tab, session.area).unwrap();
        let input = |events| egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(780., 530.))),
            events,
            ..Default::default()
        };
        let output = ctx.run_ui(input(vec![]), |ui| picker.preview(ui, 299.));
        let pos = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Mesh(mesh) if mesh.texture_id == tab.texture.id() => {
                    Some(mesh.calc_bounds().center())
                }
                _ => None,
            })
            .expect("synthetic preview");
        output.drop_without_applying_deltas();
        let click = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        ctx.run_ui(
            input(vec![
                egui::Event::PointerMoved(pos),
                click(true),
                click(false),
            ]),
            |ui| picker.preview(ui, 299.),
        )
        .drop_without_applying_deltas();
        assert_eq!(picker.draft, Some(picker.field.at(Vec2::splat(0.5))));
        assert_ne!(picker.draft, tab.folder_settings.scan_area);
        assert_eq!(tab.folder_settings.scan_area, session.area);
        assert_eq!(session.options(picker.draft).area, picker.draft);
    }

    #[test]
    fn only_a_complete_manual_focus_readback_accepts_a_strip_sample() {
        let report = || ScanFocusReport {
            requested: 7,
            before_scan: 7,
            after_scan: Some(7),
            same_strip_index: true,
            matched_before_and_after: true,
            warning: None,
        };
        assert!(verify_focus(1250, Some(7), Some(&report())).is_ok());
        assert!(verify_focus(1250, Some(7), None).is_err());
        assert!(verify_focus(1250, None, None).is_ok());
        assert!(verify_focus(1250, None, Some(&report())).is_err());
        for bad in [
            ScanFocusReport {
                same_strip_index: false,
                ..report()
            },
            ScanFocusReport {
                requested: 8,
                ..report()
            },
            ScanFocusReport {
                before_scan: 8,
                ..report()
            },
            ScanFocusReport {
                after_scan: None,
                ..report()
            },
            ScanFocusReport {
                after_scan: Some(0),
                ..report()
            },
            ScanFocusReport {
                matched_before_and_after: false,
                ..report()
            },
            ScanFocusReport {
                warning: Some("release".into()),
                ..report()
            },
        ] {
            assert!(verify_focus(1250, Some(7), Some(&bad)).is_err());
        }
    }

    #[test]
    fn observed_zero_after_focus_one_is_a_warning_only_on_the_same_frame() {
        let mut report = ScanFocusReport {
            requested: 1,
            before_scan: 1,
            after_scan: Some(0),
            same_strip_index: true,
            matched_before_and_after: false,
            warning: None,
        };
        let requested = Setting::FilmStrip { focus: 1 };
        assert_eq!(
            verify_focus(1250, requested.focus(), Some(&report)).unwrap(),
            Some(0)
        );
        assert_eq!(requested.focus(), Some(1));
        assert!(!Setting::FilmStrip { focus: 0 }.valid(Carrier::FilmStrip));
        report.same_strip_index = false;
        assert!(verify_focus(1250, Some(1), Some(&report)).is_err());
        report.same_strip_index = true;
        report.warning = Some("Release failed".into());
        assert!(verify_focus(1250, Some(1), Some(&report)).is_err());
        report.warning = None;
        report.before_scan = 8;
        assert!(verify_focus(1250, Some(1), Some(&report)).is_err());
        report.requested = 8;
        assert!(verify_focus(1250, Some(8), Some(&report)).is_err());
        assert_eq!(verify_focus(5000, Some(8), Some(&report)).unwrap(), Some(0));
        report.same_strip_index = false;
        assert!(verify_focus(5000, Some(8), Some(&report)).is_err());
        report.same_strip_index = true;
        report.warning = Some("Release failed".into());
        assert!(verify_focus(5000, Some(8), Some(&report)).is_err());
    }

    #[test]
    fn only_a_verified_high_resolution_pair_can_replace_the_slider() {
        assert!(strip_supported(1250, None));
        assert!(strip_supported(5000, Some([1, 8])));
        for choices in [None, Some([1, 1]), Some([1, 7]), Some([1, 30])] {
            assert!(!strip_supported(5000, choices));
        }
        assert!(!strip_supported(2500, Some([1, 8])));
        let mut high = session(Path::new("synthetic"), Carrier::FilmStrip);
        high.ppi = 5000;
        for focus in 0..=31 {
            let value = Setting::FilmStrip { focus };
            assert_eq!(high.accepts(&value), matches!(focus, 1 | 8));
            let [a, b] = strip_values(5000, focus);
            assert!(high.accepts(&a) && high.accepts(&b) && a != b);
        }
    }

    #[test]
    fn choices_are_scoped_and_never_request_ir_or_send_a_height() {
        let folder = tempfile::tempdir().unwrap();
        let strip = session(folder.path(), Carrier::FilmStrip);
        let holder = session(folder.path(), Carrier::EpsonHolder);
        assert_ne!(strip.preference, holder.preference);
        assert_ne!(
            strip.preference,
            preference_path(folder.path(), "Synthetic", "test:2", strip.carrier)
        );
        let value = Setting::FilmStrip { focus: 30 };
        let note = Setting::EpsonHolder {
            height_note: "Second mark".into(),
        };
        assert_eq!(note.focus(), None);
        for s in [&strip, &holder] {
            assert_eq!(s.options(s.area).resolution_ppi, s.ppi);
            assert_eq!(s.options(s.area).area, s.area);
            assert!(!s.options(s.area).infrared);
            assert_eq!(s.options(s.area).slide_exposure_percent, None);
        }
        assert!(strip.save(&note, None).is_err());
        assert!(holder.save(&value, None).is_err());
        assert!(strip.save(&Setting::FilmStrip { focus: 31 }, None).is_err());
        strip.save(&value, None).unwrap();
        holder.save(&note, None).unwrap();
        assert_eq!(strip.read().unwrap(), Some(value));
        assert_eq!(holder.read().unwrap(), Some(note));
    }

    #[test]
    fn failed_save_keeps_active_and_external_settings_intact() {
        let folder = tempfile::tempdir().unwrap();
        let strip = session(folder.path(), Carrier::FilmStrip);
        fs::write(&strip.preference, "Other settings").unwrap();
        let ctx = egui::Context::default();
        let mut tab = Workspace::new(&ctx, super::super::settings::Preferences::default());
        tab.focus_input = 12;
        tab.folder_settings.manual_focus = Some(12);
        let result = strip
            .clone()
            .save_choice(Setting::FilmStrip { focus: 14 }, None);
        assert!(result.is_err());
        let (tx, rx) = std::sync::mpsc::channel();
        tab.operation = Some(rx);
        tx.send(result).unwrap();
        tab.poll_operation(&ctx);
        assert_eq!(tab.focus_input, 12);
        assert_eq!(tab.folder_settings.manual_focus, Some(12));
        assert_eq!(
            fs::read_to_string(strip.preference).unwrap(),
            "Other settings"
        );
    }

    #[test]
    fn a_wide_synthetic_pair_uses_identical_native_pixel_windows() {
        let sample = |focus| Sample {
            size: [6000, 3],
            requested: Setting::FilmStrip { focus },
            after: Some(focus),
            rgb: vec![[130; 3]; 18000],
            visible: None,
            name: "Synthetic".into(),
        };
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut dialog = Dialog {
            session: session(Path::new("synthetic"), Carrier::FilmStrip),
            area: None,
            picker: None,
            values: [7, 9].map(|focus| Setting::FilmStrip { focus }),
            previous: None,
            samples: [Some(sample(7)), Some(sample(9))],
            zoom: 1,
            pan: vec2(1100., 0.),
        };
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            ctx.set_theme(theme);
            for _ in 0..2 {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(780., 530.))),
                    ..Default::default()
                };
                ctx.run_ui(input, |_| {
                    dialog.show(&ctx, false, "Synthetic comparison");
                })
                .drop_without_applying_deltas();
            }
            let [a, b] = dialog
                .samples
                .each_ref()
                .map(|s| s.as_ref().unwrap().visible.as_ref().unwrap().0);
            assert_eq!(a, b);
            assert_eq!(a[1], 0);
            assert_eq!(a[3], 3);
            assert!(a[2] < 390 && a[0] + a[2] / 2 == 4100);
        }
        let project_area = dialog.session.area;
        dialog.set_area(Some(
            Field::new(Carrier::FilmStrip, 1250).unwrap().at(Vec2::ZERO),
        ));
        assert!(dialog.samples.iter().all(Option::is_none));
        assert_eq!(dialog.session.area, project_area);
    }
}
