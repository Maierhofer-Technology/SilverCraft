use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, RichText, Stroke, TextureHandle, Ui, pos2, vec2,
};
use scanner_interface::{RawFrame, replay_frame};
use silvercraft::{ScannerCandidate, export_replay_frame, scanner_candidates};

const ORANGE: Color32 = Color32::from_rgb(248, 151, 77);
const PANEL: Color32 = Color32::from_rgb(39, 42, 45);
const BED: Color32 = Color32::from_rgb(23, 25, 27);
const MUTED: Color32 = Color32::from_rgb(172, 178, 181);

pub fn launch() -> eframe::Result {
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
        Box::new(|cc| Ok(Box::new(Workspace::new(&cc.egui_ctx)))),
    )
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Capture,
    Inspect,
    Export,
}

struct Workspace {
    frame: RawFrame,
    texture: TextureHandle,
    histogram: [[usize; 64]; 3],
    candidates: Result<Vec<ScannerCandidate>, String>,
    tab: Tab,
    invert_preview: bool,
    actual_size: bool,
    status: String,
}

impl Workspace {
    fn new(ctx: &egui::Context) -> Self {
        ctx.set_theme(egui::Theme::Dark);
        ctx.global_style_mut(|style| {
            style.visuals.panel_fill = PANEL;
            style.visuals.selection.bg_fill = Color32::from_rgb(105, 61, 36);
            style.visuals.selection.stroke = Stroke::new(1.0, ORANGE);
            style.spacing.button_padding = vec2(12.0, 5.0);
        });
        let frame = replay_frame();
        let texture = Self::texture(ctx, &frame, false);
        let histogram = Self::histogram(&frame);
        Self {
            frame,
            texture,
            histogram,
            candidates: scanner_candidates().map_err(|e| e.to_string()),
            tab: Tab::Capture,
            invert_preview: false,
            actual_size: false,
            status: "Synthetic replay loaded".into(),
        }
    }

    fn texture(ctx: &egui::Context, frame: &RawFrame, invert: bool) -> TextureHandle {
        let rgb: Vec<u8> = frame
            .samples()
            .iter()
            .map(|sample| {
                let byte = (sample >> 8) as u8;
                if invert { 255 - byte } else { byte }
            })
            .collect();
        let image =
            egui::ColorImage::from_rgb([frame.width() as usize, frame.height() as usize], &rgb);
        ctx.load_texture("replay-preview", image, egui::TextureOptions::NEAREST)
    }

    fn histogram(frame: &RawFrame) -> [[usize; 64]; 3] {
        let mut bins = [[0; 64]; 3];
        for rgb in frame.samples().as_chunks::<3>().0 {
            for (channel, &value) in rgb.iter().enumerate() {
                bins[channel][usize::from(value >> 10)] += 1;
            }
        }
        bins
    }

    fn export(&mut self) {
        let path = rfd::FileDialog::new()
            .set_title("Export uncorrected 16-bit TIFF")
            .add_filter("16-bit RGB TIFF", &["tif", "tiff"])
            .set_file_name("synthetic-negative.tif")
            .save_file();
        if let Some(path) = path {
            self.status = match export_replay_frame(&self.frame, &path) {
                Ok(_) => format!("Verified TIFF saved to {}", path.display()),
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
                (Tab::Inspect, "Inspect"),
                (Tab::Export, "Export"),
            ] {
                ui.selectable_value(&mut self.tab, tab, name);
            }
        });
        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);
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
                if ribbon_button(ui, Glyph::Film, "Load replay").clicked() {
                    self.frame = replay_frame();
                    self.texture = Self::texture(ui.ctx(), &self.frame, self.invert_preview);
                    self.histogram = Self::histogram(&self.frame);
                    self.status = "Synthetic replay loaded".into();
                }
            }
            Tab::Inspect => {
                ui.selectable_value(&mut self.actual_size, false, "Fit frame");
                ui.selectable_value(&mut self.actual_size, true, "Actual pixels");
                ui.separator();
                if ui
                    .checkbox(&mut self.invert_preview, "Invert preview")
                    .changed()
                {
                    self.texture = Self::texture(ui.ctx(), &self.frame, self.invert_preview);
                }
            }
            Tab::Export => {
                if ribbon_button(ui, Glyph::Save, "Save RGB16 TIFF…").clicked() {
                    self.export();
                }
                ui.separator();
                ui.weak("Uncorrected samples · readback verified on save");
            }
        });
    }

    fn sources(&self, ui: &mut Ui) {
        section(ui, "Capture sources");
        ui.label(RichText::new("Synthetic replay").strong().color(ORANGE));
        ui.small("Software test target");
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
                    ui.small("Discovery only");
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
            ("Source", "Synthetic replay".into()),
            (
                "Dimensions",
                format!("{} × {} px", self.frame.width(), self.frame.height()),
            ),
            ("Sample format", "RGB · 16-bit unsigned".into()),
            ("Processing", "Uncorrected".into()),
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
        let name = if self.invert_preview {
            "Synthetic negative  /  Inverted preview"
        } else {
            "Synthetic negative  /  Transmission preview"
        };
        painter.text(
            area.left_top() + vec2(12.0, 12.0),
            Align2::LEFT_TOP,
            name,
            FontId::proportional(14.0),
            MUTED,
        );
    }
}

#[derive(Clone, Copy)]
enum Glyph {
    Refresh,
    Film,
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
        let panel = egui::Frame::new().fill(PANEL).inner_margin(12);
        egui::Panel::top("ribbon")
            .exact_size(104.0)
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
