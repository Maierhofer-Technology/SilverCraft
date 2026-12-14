//! The repair preview stays separate from the archive, density meter and proof.
use super::{
    FilmProof, Icon, Operation, RawFrame, ShadingCalibration, Workspace, ribbon, section, theme,
};
use eframe::egui::{
    self, Align2, Color32, FontId, Key, Modifiers, PointerButton, Pos2, Rect, Stroke,
    TextureHandle, Ui, Vec2, pos2, vec2,
};
use silvercraft::{
    repair::{Brush, Recipe, Rendered},
    repair_io,
};
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

const MASK: Color32 = Color32::from_rgb(255, 74, 108);

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum View {
    Result,
    Original,
    Mask,
    Infrared,
}

pub(super) type ResultFrame = io::Result<(Recipe, Option<Rendered>)>;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Tile {
    x: usize,
    y: usize,
    step: usize,
    view: View,
}

struct ScanView<'a> {
    source: &'a RawFrame,
    rendered: Option<&'a Rendered>,
    proof: &'a FilmProof,
    shading: Option<&'a ShadingCalibration>,
}

impl ScanView<'_> {
    fn image(&self, tile: Tile, [end_x, end_y]: [usize; 2]) -> egui::ColorImage {
        let Tile { x, y, step, view } = tile;
        let width = self.source.width() as usize;
        let size = [(end_x - x).div_ceil(step), (end_y - y).div_ceil(step)];
        let mut pixels = Vec::with_capacity(size[0] * size[1]);
        let frame = match (view, self.rendered) {
            (View::Result, Some(result)) => &result.frame,
            _ => self.source,
        };
        let ir = self
            .source
            .infrared_samples()
            .filter(|_| view == View::Infrared);
        let mask = self
            .rendered
            .filter(|_| view == View::Mask)
            .map(|result| &result.mask);
        let rgb = frame.samples().as_chunks::<3>().0;
        for row in (y..end_y).step_by(step) {
            for col in (x..end_x).step_by(step) {
                let i = row * width + col;
                let mut color = if let Some(ir) = ir {
                    Color32::from_gray((ir[i] >> 8) as u8)
                } else {
                    self.proof.color(col, rgb[i], self.shading)
                };
                // Keep one-pixel dust visible even at fit magnification.
                if let Some(mask) = mask
                    && (row..(row + step).min(end_y)).any(|r| {
                        mask[r * width + col..r * width + (col + step).min(end_x)].contains(&1)
                    })
                {
                    color = color.lerp_to_gamma(MASK, 0.8);
                }
                pixels.push(color);
            }
        }
        egui::ColorImage::new(size, pixels)
    }

    // Keep only visible tiles. Panning reuses overlapping tiles, and at 1:1
    // or closer every texel comes from exactly one original source pixel.
    fn paint(
        &self,
        painter: &egui::Painter,
        image: Rect,
        scale: f32,
        view: View,
        tiles: &mut HashMap<Tile, TextureHandle>,
    ) {
        let visible = image.intersect(painter.clip_rect());
        if !visible.is_positive() {
            return;
        }
        let ctx = painter.ctx();
        let step = (1.0 / (scale * ctx.pixels_per_point())).round().max(1.0) as usize;
        let side = ctx.input(|i| i.max_texture_side).clamp(1, 256) * step;
        let first = (visible.min - image.min) / scale;
        let last = (visible.max - image.min) / scale;
        let xs = (first.x as usize / side * side)
            ..(last.x.ceil() as usize).min(self.source.width() as usize);
        let ys = (first.y as usize / side * side)
            ..(last.y.ceil() as usize).min(self.source.height() as usize);
        tiles.retain(|tile, _| {
            tile.view == view && tile.step == step && xs.contains(&tile.x) && ys.contains(&tile.y)
        });
        for y in ys.step_by(side) {
            for x in xs.clone().step_by(side) {
                let end_x = (x + side).min(self.source.width() as usize);
                let end_y = (y + side).min(self.source.height() as usize);
                let key = Tile { x, y, step, view };
                let texture = tiles.entry(key).or_insert_with(|| {
                    let options = if step == 1 {
                        egui::TextureOptions::NEAREST
                    } else {
                        egui::TextureOptions::LINEAR
                    };
                    ctx.load_texture("scan-detail", self.image(key, [end_x, end_y]), options)
                });
                let rect = Rect::from_min_max(
                    image.min + vec2(x as f32, y as f32) * scale,
                    image.min + vec2(end_x as f32, end_y as f32) * scale,
                );
                painter.image(
                    texture.id(),
                    rect,
                    Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
        }
    }
}

pub(super) struct Panel {
    loaded: bool,
    load_error: Option<String>,
    recipe: Recipe,
    rendered: Option<Rendered>,
    tiles: HashMap<Tile, TextureHandle>,
    brush: Brush,
    radius: u32,
    sensitivity: u8,
    view: View,
    // Zero is fit, otherwise physical display pixels per source pixel.
    zoom: f32,
    pan: Vec2,
    points: Vec<[u32; 2]>,
    panning: bool,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            loaded: false,
            load_error: None,
            recipe: Recipe::default(),
            rendered: None,
            tiles: HashMap::new(),
            brush: Brush::Heal,
            radius: 5,
            sensitivity: 50,
            view: View::Result,
            zoom: 0.0,
            pan: Vec2::ZERO,
            points: vec![],
            panning: false,
        }
    }
}

impl Panel {
    pub(super) fn invalidate_tiles(&mut self) {
        self.tiles.clear();
    }

    pub(super) fn cancel_drag(&mut self) {
        self.points.clear();
        self.panning = false;
    }

    fn set_zoom(&mut self, zoom: f32) {
        self.pan = if self.zoom == 0.0 {
            Vec2::ZERO
        } else {
            self.pan * (zoom / self.zoom)
        };
        self.zoom = zoom;
        self.cancel_drag();
    }

    fn count(&self) -> usize {
        self.rendered.as_ref().map_or(0, |result| result.count)
    }
}

fn output_dialog(path: &Path, folder: Option<&Path>, suffix: &str, title: &str) -> Option<PathBuf> {
    let name = path.file_stem()?.to_string_lossy();
    let mut dialog = rfd::FileDialog::new()
        .set_title(title)
        .add_filter("16-bit TIFF", &["tiff", "tif"]);
    if let Some(folder) = folder {
        dialog = dialog.set_directory(folder);
    }
    let mut output = dialog
        .set_file_name(format!("{name}-{suffix}.tiff"))
        .save_file()?;
    if output.extension().is_none() {
        output.set_extension("tiff");
    }
    Some(output)
}

fn run_recipe(path: &Path, frame: &RawFrame, change: Option<Recipe>) -> ResultFrame {
    let mut recipe = match change {
        None => Recipe::load(path, frame)?,
        Some(recipe) => recipe,
    };
    let rendered = (!recipe.is_empty())
        .then(|| recipe.render(frame))
        .transpose()?;
    if recipe.is_dirty() {
        recipe.save(path, frame)?;
    }
    Ok((recipe, rendered))
}

impl Workspace {
    /// Inspect measures the original RGB samples, regardless of the current
    /// repair view. Share its visible tile cache without changing that view.
    pub(super) fn paint_original_pixels(
        &mut self,
        painter: &egui::Painter,
        image: Rect,
        scale: f32,
    ) {
        ScanView {
            source: &self.frame,
            rendered: None,
            proof: &self.proof,
            shading: self.shading.as_ref(),
        }
        .paint(
            painter,
            image,
            scale,
            View::Original,
            &mut self.repair.tiles,
        );
    }

    pub(super) fn load_repairs(&mut self, ctx: &egui::Context) {
        if self.repair.loaded
            || self.repair.load_error.is_some()
            || self.operation.is_some()
            || self.selected_path().is_none()
        {
            return;
        }
        self.process_recipe(ctx, None);
    }

    fn process_recipe(&mut self, ctx: &egui::Context, change: Option<Recipe>) {
        let Some(path) = self.selected_path().map(Path::to_owned) else {
            return;
        };
        let frame = Arc::clone(&self.frame);
        let status = if change.is_some() {
            "Applying repairs…"
        } else {
            "Reading repairs…"
        };
        self.start_operation(ctx, status, move || {
            Ok(Operation::RepairReady(Box::new(run_recipe(
                &path, &frame, change,
            ))))
        });
    }

    fn edit_recipe(
        &mut self,
        ctx: &egui::Context,
        edit: impl FnOnce(&mut Recipe) -> io::Result<()>,
    ) {
        if self.operation.is_some() || !self.repair.loaded {
            return;
        }
        let mut next = self.repair.recipe.clone();
        if let Err(error) = edit(&mut next) {
            self.status = error.to_string();
        } else if next.is_dirty() {
            self.process_recipe(ctx, Some(next));
        }
    }

    pub(super) fn apply_repair(&mut self, _ctx: &egui::Context, result: ResultFrame) {
        let (recipe, rendered) = match result {
            Ok(result) => result,
            Err(error) => {
                self.status = error.to_string();
                if !self.repair.loaded {
                    self.repair.load_error = Some(self.status.clone());
                } else if let Some(value) = self.repair.recipe.infrared() {
                    self.repair.sensitivity = value;
                }
                return;
            }
        };
        self.repair.loaded = true;
        self.repair.load_error = None;
        self.repair.recipe = recipe;
        self.repair.rendered = rendered;
        if let Some(value) = self.repair.recipe.infrared() {
            self.repair.sensitivity = value;
        }
        self.repair.invalidate_tiles();
        self.status = if self.repair.recipe.is_empty() {
            "Original TIFF · Click a spot or trace a scratch to repair it.".into()
        } else {
            format!(
                "{} masked pixels · Edits saved beside the TIFF · Original preserved",
                self.repair.count()
            )
        };
    }

    fn pair_ir(&mut self, ctx: &egui::Context, embedded: bool) {
        let Some(path) = self.selected_path().map(Path::to_owned) else {
            return;
        };
        let ir = if embedded {
            path.clone()
        } else {
            let Some(file) = rfd::FileDialog::new()
                .set_title("Choose the registered grayscale infrared TIFF")
                .add_filter("Infrared TIFF", &["tiff", "tif"])
                .pick_file()
            else {
                return;
            };
            file
        };
        self.with_dialog_directory(
            ctx,
            path.parent().map(Path::to_owned),
            move |tab, ctx, folder| {
                let Some(output) =
                    output_dialog(&path, folder, "rgbi", "Save a new RGB + IR archive")
                else {
                    return;
                };
                tab.start_operation(ctx, "Verifying the RGB and infrared planes…", move || {
                    repair_io::pair_infrared(&path, &ir, &output)?;
                    Ok(Operation::Paired(output))
                });
            },
        );
    }

    pub(super) fn save_repaired_copy(&mut self, ctx: &egui::Context) {
        if self.operation.is_some() || self.repair.count() == 0 {
            return;
        }
        let Some(path) = self.selected_path().map(Path::to_owned) else {
            return;
        };
        let displayed = self.repair.recipe.clone();
        self.with_dialog_directory(
            ctx,
            path.parent().map(Path::to_owned),
            move |tab, ctx, folder| {
                let Some(output) =
                    output_dialog(&path, folder, "repaired", "Save repaired RGB16 copy")
                else {
                    return;
                };
                tab.start_operation(ctx, "Verifying the repaired copy…", move || {
                    repair_io::export_checked(&path, &output, &displayed)?;
                    Ok(Operation::RepairedCopy(output))
                });
            },
        );
    }

    fn history(&mut self, ctx: &egui::Context, redo: bool) {
        self.edit_recipe(ctx, |recipe| {
            if redo {
                recipe.redo();
            } else {
                recipe.undo();
            }
            Ok(())
        });
    }

    pub(super) fn repair_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)) {
            self.history(ctx, true);
        } else if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Z)) {
            self.history(ctx, false);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.repair.cancel_drag();
        }
    }

    pub(super) fn repair_actions(&mut self, ui: &mut Ui) {
        let enabled =
            self.operation.is_none() && self.selected_path().is_some() && self.repair.loaded;
        ribbon::group(ui, "Brush", 159.0, |ui| {
            for (brush, name, icon, tip) in [
                (
                    Brush::Heal,
                    "Heal",
                    Icon::Repair,
                    "Paint over dust or a scratch",
                ),
                (
                    Brush::Erase,
                    "Restore",
                    Icon::Refresh,
                    "Remove a repair and reveal the original samples",
                ),
            ] {
                if ribbon::action(ui, icon, name, enabled, self.repair.brush == brush)
                    .on_hover_text(tip)
                    .clicked()
                {
                    self.repair.brush = brush;
                    if matches!(self.repair.view, View::Original | View::Infrared) {
                        self.repair.view = View::Result;
                    }
                }
            }
        });
        ui.separator();
        ribbon::group(ui, "History", 159.0, |ui| {
            if ribbon::action(
                ui,
                Icon::Previous,
                "Undo",
                enabled && self.repair.recipe.can_undo(),
                false,
            )
            .clicked()
            {
                self.history(ui.ctx(), false);
            }
            if ribbon::action(
                ui,
                Icon::Next,
                "Redo",
                enabled && self.repair.recipe.can_redo(),
                false,
            )
            .clicked()
            {
                self.history(ui.ctx(), true);
            }
        });
        ui.separator();
        ribbon::group(ui, "Compare", 159.0, |ui| {
            for (view, label, icon) in [
                (View::Original, "Original", Icon::Inspect),
                (View::Mask, "Mask", Icon::Focus),
            ] {
                let active = self.repair.view == view;
                if ribbon::action(ui, icon, label, enabled, active).clicked() {
                    self.repair.view = if active { View::Result } else { view };
                    self.repair.cancel_drag();
                }
            }
        });
        ui.separator();
        ribbon::group(ui, "RGB16 TIFF", 82.0, |ui| {
            if ribbon::action(
                ui,
                Icon::Save,
                "Save copy…",
                enabled && self.repair.count() > 0,
                false,
            )
            .clicked()
            {
                self.save_repaired_copy(ui.ctx());
            }
        });
    }

    pub(super) fn repair_panel(&mut self, ui: &mut Ui) {
        if self.selected_path().is_none() {
            section(ui, "Choose a TIFF");
            ui.label("Scan a frame in Capture or open an RGB16 TIFF to start repairing.");
            if ui.button("Open TIFF…").clicked() {
                self.open_dialog(ui.ctx());
            }
            return;
        }
        if let Some(error) = &self.repair.load_error {
            section(ui, "Repairs unavailable");
            ui.colored_label(ui.visuals().error_fg_color, error);
            ui.small("The original is intact. Check the .repair.json file beside it, then reload.");
            if ui
                .add_enabled(self.operation.is_none(), egui::Button::new("Reload frame"))
                .clicked()
                && let Some(path) = self.selected_path().map(Path::to_owned)
            {
                self.open_file(ui.ctx(), path);
            }
            return;
        }
        let ready = self.operation.is_none() && self.repair.loaded;
        let has_ir = self.frame.infrared_samples().is_some();
        section(ui, "Manual repair");
        ui.label("Brush radius");
        ui.spacing_mut().slider_width = (ui.available_width() - 62.0).max(46.0);
        ui.add(egui::Slider::new(&mut self.repair.radius, 1..=64).suffix(" px"));
        ui.small("Click a spot or drag along a scratch. Restore also excludes automatic repairs.");
        ui.separator();
        section(ui, "Infrared repair");
        if has_ir {
            if self.frame.infrared_requires_alignment() {
                ui.small("Native IR · Automatic checks alignment in 24 regions and shifts a working copy for the mask. The archive and infrared view retain the original samples.");
            }
            let infrared = self.repair.view == View::Infrared;
            if ui
                .selectable_label(infrared, "View infrared")
                .on_hover_text("Check alignment against Original at the same zoom and position")
                .clicked()
            {
                self.repair.view = if infrared {
                    View::Result
                } else {
                    View::Infrared
                };
                self.repair.cancel_drag();
            }
            let mut auto = self.repair.recipe.infrared().is_some();
            if ui
                .add_enabled(ready, egui::Checkbox::new(&mut auto, "Automatic"))
                .changed()
            {
                let sensitivity = self.repair.sensitivity;
                self.repair.view = if auto { View::Mask } else { View::Result };
                self.edit_recipe(ui.ctx(), |r| r.set_infrared(auto.then_some(sensitivity)));
            }
            ui.label("Sensitivity");
            let change = ui.add_enabled(
                auto && ready,
                egui::Slider::new(&mut self.repair.sensitivity, 1..=100),
            );
            if change.drag_stopped() || change.changed() && !change.dragged() {
                let sensitivity = self.repair.sensitivity;
                self.edit_recipe(ui.ctx(), |r| r.set_infrared(Some(sensitivity)));
            }
            ui.small("Review the pink mask. Use manual repair on silver-based B&W and Kodachrome.");
        } else {
            ui.small("RGB only. Pair an aligned IR scan with the same crop and orientation. This creates a new archive.");
            ui.add_enabled_ui(ready, |ui| {
                if ui.button("Pair IR TIFF…").clicked() {
                    self.pair_ir(ui.ctx(), false);
                }
                if ui
                    .button("Use page 2 as IR…")
                    .on_hover_text(
                        "For a two-page HDRi TIFF with a registered grayscale second image",
                    )
                    .clicked()
                {
                    self.pair_ir(ui.ctx(), true);
                }
            });
        }
        ui.separator();
        section(ui, "View");
        ui.horizontal_wrapped(|ui| {
            for (label, zoom) in [
                ("Fit", 0.0),
                ("1:1", 1.0),
                ("2×", 2.0),
                ("4×", 4.0),
                ("8×", 8.0),
            ] {
                if ui
                    .selectable_label(self.repair.zoom == zoom, label)
                    .clicked()
                {
                    self.repair.set_zoom(zoom);
                }
            }
        });
        let proof_label = self.proof_label();
        if ui
            .add_enabled(
                self.repair.view != View::Infrared,
                egui::Checkbox::new(&mut self.invert_preview, proof_label),
            )
            .changed()
        {
            self.sync_preview(ui.ctx());
        }
        ui.small("Hold Space and drag to pan. Zoom with the wheel.");
        ui.separator();
        ui.strong(format!("{} masked pixels", self.repair.count()));
        ui.small("Edits save automatically in a .repair.json file. Save copy writes a separate RGB16 TIFF.");
        if ui
            .add_enabled(
                ready && !self.repair.recipe.is_empty(),
                egui::Button::new("Clear repairs"),
            )
            .clicked()
        {
            self.edit_recipe(ui.ctx(), |r| {
                r.clear();
                Ok(())
            });
        }
    }

    pub(super) fn repair_canvas(&mut self, ui: &mut Ui) {
        let (response, painter) =
            ui.allocate_painter(ui.available_size(), egui::Sense::click_and_drag());
        let area = response.rect;
        let size = vec2(self.frame.width() as f32, self.frame.height() as f32);
        let ppp = ui.ctx().pixels_per_point();
        let top = if area.height() > 115.0 { 32.0 } else { 0.0 };
        let viewport = Rect::from_min_max(area.min + vec2(0.0, top), area.max);
        let fit = ((viewport.width() - 12.0) / size.x)
            .min((viewport.height() - 12.0) / size.y)
            .max(0.00001);
        let display_label = self.display_label();
        let panel = &mut self.repair;
        let mut scale = if panel.zoom == 0.0 {
            fit
        } else {
            panel.zoom / ppp
        };
        if let Some(pos) = response.hover_pos().filter(|pos| viewport.contains(*pos)) {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 && panel.points.is_empty() {
                let zoom = (scale * ppp * (scroll * 0.007).exp()).clamp((fit * ppp).min(1.0), 16.0);
                let delta = pos - viewport.center();
                panel.pan = delta - (delta - panel.pan) * (zoom / ppp / scale);
                panel.zoom = zoom;
                scale = zoom / ppp;
            }
        }
        let space = ui.input(|i| i.key_down(Key::Space));
        if response.drag_started() {
            panel.panning = space || response.drag_started_by(PointerButton::Middle);
        }
        if panel.panning && response.dragged() {
            panel.pan += response.drag_delta();
        }
        let limit = ((size * scale - viewport.size()) * 0.5).max(Vec2::ZERO);
        panel.pan = panel.pan.clamp(-limit, limit);
        let image = Rect::from_center_size(viewport.center() + panel.pan, size * scale);
        let paint = painter.with_clip_rect(viewport.intersect(painter.clip_rect()));
        paint.rect_filled(image.expand(3.0), 2, Color32::BLACK);
        ScanView {
            source: &self.frame,
            rendered: panel.rendered.as_ref(),
            proof: &self.proof,
            shading: self.shading.as_ref(),
        }
        .paint(&paint, image, scale, panel.view, &mut panel.tiles);
        let can_draw = ui.is_enabled()
            && !panel.panning
            && !space
            && self.operation.is_none()
            && panel.loaded
            && matches!(panel.view, View::Result | View::Mask);
        let pixel = |point: Pos2| {
            pixel_at(
                point,
                image,
                viewport,
                [self.frame.width(), self.frame.height()],
            )
        };
        let center = |[x, y]: [u32; 2]| image.min + vec2(x as f32 + 0.5, y as f32 + 0.5) * scale;
        let radius = (scale * panel.radius as f32).max(1.5);
        let color = if panel.brush == Brush::Heal {
            MASK
        } else {
            Color32::from_rgb(77, 211, 255)
        };
        if let Some(pos) = response.hover_pos().filter(|pos| pixel(*pos).is_some()) {
            if can_draw {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
                paint.circle_stroke(pos, radius, Stroke::new(3.0, Color32::BLACK));
                paint.circle_stroke(pos, radius, Stroke::new(1.5, color));
            } else if space || panel.panning {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            }
        }
        let mut released = false;
        if can_draw {
            let start_allowed = response.contains_pointer() || response.is_pointer_button_down_on();
            released = ui.input(|input| {
                record_points(&mut panel.points, &input.events, start_allowed, pixel)
            });
            if !panel.points.is_empty() {
                let stroke = Stroke::new(2.0 * radius, color.gamma_multiply(0.68));
                if panel.points.len() == 1 {
                    paint.circle_filled(center(panel.points[0]), radius, stroke.color);
                } else {
                    paint.line(panel.points.iter().copied().map(center).collect(), stroke);
                }
            }
        }
        let label = match panel.view {
            View::Original => "Original",
            View::Mask => "Repair mask",
            View::Result => "Result",
            View::Infrared => "Infrared",
        };
        if top > 0.0 {
            let title = format!(
                "{label}  ·  {:.0}%  ·  {}",
                scale * ppp * 100.0,
                if panel.view == View::Infrared {
                    "Gray16"
                } else {
                    display_label
                }
            );
            painter.text(
                area.left_top() + vec2(7.0, 6.0),
                Align2::LEFT_TOP,
                title,
                FontId::proportional(12.5),
                theme::palette(ui).ink,
            );
        }
        if released && can_draw && !panel.points.is_empty() {
            let points = std::mem::take(&mut panel.points);
            let brush = panel.brush;
            let radius = panel.radius;
            self.edit_recipe(ui.ctx(), |r| r.stroke(brush, radius, points));
        } else if response.drag_stopped() || !ui.input(|i| i.pointer.any_down()) {
            panel.cancel_drag();
        }
    }
}

// macOS can deliver the press, several moves and the release in one repaint.
// Preserve their order even if egui never reports an intermediate drag frame.
fn record_points(
    points: &mut Vec<[u32; 2]>,
    events: &[egui::Event],
    start_allowed: bool,
    pixel: impl Fn(Pos2) -> Option<[u32; 2]>,
) -> bool {
    use egui::Event;
    for event in events {
        let (pos, released) = match *event {
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: true,
                ..
            } if start_allowed => (pos, false),
            Event::PointerMoved(pos) if !points.is_empty() => (pos, false),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: false,
                ..
            } if !points.is_empty() => (pos, true),
            Event::WindowFocused(false) => {
                points.clear();
                continue;
            }
            Event::PointerGone if !points.is_empty() => return true,
            _ => continue,
        };
        let Some(point) = pixel(pos) else {
            // End at the boundary. Re-entry must not create a straight line
            // across a region the user never painted.
            if !points.is_empty() {
                return true;
            }
            continue;
        };
        if points.last() != Some(&point) {
            points.push(point);
        }
        if released {
            return true;
        }
    }
    false
}

fn pixel_at(
    point: Pos2,
    image: Rect,
    viewport: Rect,
    [width, height]: [u32; 2],
) -> Option<[u32; 2]> {
    if !image.contains(point) || !viewport.contains(point) || !image.is_positive() {
        return None;
    }
    let fraction = (point - image.min) / image.size();
    Some([
        ((fraction.x * width as f32) as u32).min(width - 1),
        ((fraction.y * height as f32) as u32).min(height - 1),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infrared_panel_previews_then_saves_the_automatic_mask_without_touching_the_archive() {
        use tiff::encoder::{TiffEncoder, colortype};
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("synthetic.tif");
        let path = dir.path().join("synthetic-rgbi.tif");
        let clean = [111, 12345, 60000].repeat(81);
        let mut rgb = clean.clone();
        rgb[120..123].fill(0);
        let mut ir = [255; 81];
        ir[40] = 0;
        {
            let mut writer = TiffEncoder::new(std::fs::File::create(&source).unwrap()).unwrap();
            let mut primary = writer.new_image::<colortype::RGB16>(9, 9).unwrap();
            primary
                .encoder()
                .write_tag(tiff::tags::Tag::ImageDescription, "Synthetic IR test")
                .unwrap();
            primary.write_data(&rgb).unwrap();
            writer.write_image::<colortype::Gray8>(9, 9, &ir).unwrap();
        }
        repair_io::pair_infrared(&source, &source, &path).unwrap();
        let archive = std::fs::read(&path).unwrap();
        let ctx = egui::Context::default();
        let mut tab = Workspace::new(&ctx, super::super::settings::Preferences::default());
        tab.open_file(&ctx, path.clone());
        tab.apply_repair(&ctx, run_recipe(&path, &tab.frame, None));
        let click = |tab: &mut Workspace, label: &str| {
            let mut draw = |events| {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(210., 740.))),
                    events,
                    ..Default::default()
                };
                ctx.run_ui(input, |ui| tab.repair_panel(ui))
            };
            let result = draw(vec![]);
            let pos = result
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        Some(text.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("Missing control: {label}"));
            result.drop_without_applying_deltas();
            for pressed in [true, false] {
                draw(vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ])
                .drop_without_applying_deltas();
            }
        };
        click(&mut tab, "View infrared");
        assert!(tab.repair.view == View::Infrared);
        assert!(!silvercraft::repair::sidecar_path(&path).exists());
        click(&mut tab, "Automatic");
        assert!(tab.repair.view == View::Mask);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while tab.operation.is_some() && std::time::Instant::now() < deadline {
            tab.poll_operation(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(tab.repair.count(), 1, "{}", tab.status);
        let saved = Recipe::load(&path, &tab.frame).unwrap();
        assert_eq!(saved.infrared(), Some(50));
        assert_eq!(saved.render(&tab.frame).unwrap().frame.samples(), clean);
        assert_eq!(std::fs::read(path).unwrap(), archive);
    }

    #[test]
    fn large_scans_keep_single_pixel_defects_and_registered_ir_at_actual_size() {
        let ctx = egui::Context::default();
        let (width, height) = (6001, 9);
        let mut rgb = [12345, 32001, 65535].repeat(width * height);
        let mut ir = vec![65535; width * height];
        let i = 3 * width + 2999; // odd row and column, absent from a 2:1 preview
        rgb[i * 3..i * 3 + 3].fill(0);
        ir[i] = 0x1234;
        let source = RawFrame::new(width as u32, height as u32, rgb)
            .unwrap()
            .with_registered_infrared(ir)
            .unwrap();
        assert!(Workspace::preview_step(&ctx, &source) > 1);
        let mut recipe = Recipe::default();
        recipe.set_infrared(Some(50)).unwrap();
        let rendered = recipe.render(&source).unwrap();
        let proof = FilmProof::new(false, [(0., 65535.); 3]);
        let scan = ScanView {
            source: &source,
            rendered: Some(&rendered),
            proof: &proof,
            shading: None,
        };
        let sample = |view, step| {
            let tile = Tile {
                x: 2998,
                y: 2,
                step,
                view,
            };
            let image = scan.image(tile, [3000, 4]);
            *image.pixels.last().unwrap()
        };
        assert_eq!(sample(View::Original, 1), Color32::BLACK);
        assert_eq!(sample(View::Infrared, 1), Color32::from_gray(0x12));
        assert_eq!(sample(View::Result, 1), Color32::from_rgb(48, 125, 255));
        assert_ne!(sample(View::Mask, 2), sample(View::Original, 2));
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(512., 100.))),
            ..Default::default()
        };
        ctx.run_ui(input, |ui| {
            let mut tiles = HashMap::new();
            let image = Rect::from_min_size(pos2(-2800., 20.), vec2(6001., 9.));
            scan.paint(ui.painter(), image, 1., View::Original, &mut tiles);
            assert!(!tiles.is_empty() && tiles.len() <= 3);
            assert!(tiles.keys().all(|tile| tile.step == 1));
            let (key, handle) = tiles.iter().next().unwrap();
            let (key, id) = (*key, handle.id());
            scan.paint(ui.painter(), image, 1., View::Original, &mut tiles);
            assert_eq!(tiles[&key].id(), id);
        })
        .drop_without_applying_deltas();
    }

    #[test]
    fn original_and_result_use_the_same_positive_proof_and_global_shading_column() {
        let ctx = egui::Context::default();
        let mut rgb = [20000, 30000, 50000].repeat(49);
        rgb[72..75].fill(50);
        let source = RawFrame::new(7, 7, rgb).unwrap();
        let mut columns = vec![[1.; 3]; 7];
        columns[5] = [2.; 3];
        let shading = ShadingCalibration::from_means([1.; 3], columns).unwrap();
        let (_, _, proof) = Workspace::texture(&ctx, &source, true, Some(&shading));
        let mut recipe = Recipe::default();
        recipe.stroke(Brush::Heal, 1, vec![[3, 3]]).unwrap();
        let rendered = recipe.render(&source).unwrap();
        let scan = ScanView {
            source: &source,
            rendered: Some(&rendered),
            proof: &proof,
            shading: Some(&shading),
        };
        let row = |view| {
            scan.image(
                Tile {
                    x: 3,
                    y: 3,
                    step: 1,
                    view,
                },
                [7, 4],
            )
            .pixels
        };
        let original = row(View::Original);
        let result = row(View::Result);
        assert_ne!(original[0], result[0]);
        assert_ne!(original[2], original[3]);
        assert_eq!(original[2..], result[2..]);
    }

    #[test]
    fn failed_load_blocks_edits_and_retries_only_after_reload() {
        let ctx = egui::Context::default();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic.tif");
        silvercraft::export_replay(&path).unwrap();
        let sidecar = silvercraft::repair::sidecar_path(&path);
        std::fs::write(&sidecar, b"invalid").unwrap();
        let mut tab = Workspace::new(&ctx, super::super::settings::Preferences::default());
        tab.open_file(&ctx, path.clone());
        tab.apply_repair(&ctx, run_recipe(&path, &tab.frame, None));
        assert!(!tab.repair.loaded && tab.repair.load_error.is_some());
        tab.load_repairs(&ctx);
        tab.edit_recipe(&ctx, |_| panic!("editing must remain disabled"));
        assert!(tab.operation.is_none());
        assert_eq!(std::fs::read(&sidecar).unwrap(), b"invalid");
        std::fs::remove_file(sidecar).unwrap();
        tab.open_file(&ctx, path.clone());
        tab.apply_repair(&ctx, run_recipe(&path, &tab.frame, None));
        assert!(tab.repair.loaded && tab.repair.load_error.is_none());
    }

    #[test]
    fn canvas_persists_a_fast_stroke_without_replacing_the_scan() {
        let ctx = egui::Context::default();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic.tif");
        silvercraft::export_replay(&path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let mut tab = Workspace::new(&ctx, super::super::settings::Preferences::default());
        tab.open_file(&ctx, path.clone());
        tab.repair.loaded = true;
        let start = pos2(200.0, 200.0);
        let end = pos2(540.0, 325.0);
        let button = |pressed, pos| egui::Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        for events in [
            vec![egui::Event::PointerMoved(start)],
            vec![
                button(true, start),
                egui::Event::PointerMoved(pos2(335.0, 315.0)),
                button(false, end),
            ],
        ] {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(780.0, 530.0))),
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| tab.repair_canvas(ui))
                .drop_without_applying_deltas();
        }
        assert!(tab.operation.is_some());
        tab.load_replay(&ctx);
        assert_eq!(tab.selected_path(), Some(path.as_path()));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while tab.operation.is_some() && std::time::Instant::now() < deadline {
            tab.poll_operation(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(tab.repair.count() > 1_000, "{}", tab.status);
        let saved = Recipe::load(&path, &tab.frame)
            .unwrap()
            .render(&tab.frame)
            .unwrap();
        assert_eq!(saved.mask, tab.repair.rendered.unwrap().mask);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn fast_and_multi_frame_brush_drags_keep_endpoints_and_turns() {
        let button = |pressed, x| egui::Event::PointerButton {
            pos: pos2(x, 12.0),
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let points_for = |p: Pos2| Some([p.x as u32, p.y as u32]);
        let gesture = [
            button(true, 1.0),
            egui::Event::PointerMoved(pos2(7.0, 5.0)),
            button(false, 11.0),
        ];
        let mut points = vec![];
        assert!(!record_points(&mut points, &gesture, false, points_for));
        assert!(points.is_empty());
        assert!(record_points(&mut points, &gesture, true, points_for));
        assert_eq!(points, [[1, 12], [7, 5], [11, 12]]);
        points.clear();
        assert!(!record_points(&mut points, &gesture[..1], true, points_for));
        assert!(record_points(&mut points, &gesture[1..], false, points_for));
        assert_eq!(points, [[1, 12], [7, 5], [11, 12]]);
        points.clear();
        let exit_and_reenter = [
            button(true, 1.0),
            egui::Event::PointerMoved(pos2(2.0, 5.0)),
            egui::Event::PointerMoved(pos2(-1.0, 6.0)),
            button(false, 50.0),
        ];
        assert!(record_points(&mut points, &exit_and_reenter, true, |p| {
            if p.x < 0.0 { None } else { points_for(p) }
        }));
        assert_eq!(points, [[1, 12], [2, 5]]);
    }

    #[test]
    fn pixels_track_zoom_pan_and_clipped_edges() {
        let viewport = Rect::from_min_size(Pos2::ZERO, vec2(240.0, 160.0));
        let image = Rect::from_min_size(pos2(-180.0, -160.0), vec2(400.0, 300.0));
        let pick = |x, y| pixel_at(pos2(x, y), image, viewport, [200, 150]);
        assert_eq!(pick(0.0, 0.0), Some([90, 80]));
        assert_eq!(pick(220.0, 140.0), Some([199, 149]));
        assert_eq!(pick(-1.0, 0.0), None);
        assert_eq!(pick(221.0, 139.0), None);
    }
}
