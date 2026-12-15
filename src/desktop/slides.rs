//! Review the archived holder overview independently of the current scanner.
use super::{Mode, Operation, Workspace, display_name, egui, naming, ribbon, theme};
use egui::{Color32, RichText, TextureHandle, Ui, pos2, vec2};
use sha2::{Digest, Sha256};
use silvercraft::{
    Carrier,
    holder::{
        self, Slot,
        slides::{Occupancy, Position},
        templates::{self, Layout},
    },
    recipes::{DeviceSettings, Recipe},
};
use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

const TITLE: &str = "Film holders";
const MAX_POSITIONS: usize = 18;

pub(super) fn is_slides(recipe: Option<&Recipe>) -> bool {
    recipe.is_some_and(|r| {
        r.carrier == Carrier::EpsonHolder
            && matches!(r.device, Some(DeviceSettings::EpsonOverview(_)))
    })
}

pub(super) fn fingerprint(path: &Path) -> io::Result<[u8; 32]> {
    let mut input = File::open(path)?;
    if !input.metadata()?.is_file() {
        return Err(io::Error::other("Open a regular film holder TIFF."));
    }
    let mut digest = Sha256::new();
    let mut buf = vec![0; 65536];
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            return Ok(digest.finalize().into());
        }
        digest.update(&buf[..n]);
    }
}

pub(super) struct Overview {
    path: PathBuf,
    fingerprint: [u8; 32],
    positions: [Position; 12],
    negatives: Result<Vec<Position>, String>,
}

impl Overview {
    pub(super) fn read(
        path: &Path,
        expected: [u8; 32],
        frame: &scanner_interface::RawFrame,
    ) -> io::Result<Self> {
        let positions: [Position; 12] = holder::inspect_slides(path)?
            .try_into()
            .map_err(|_| io::Error::other("Expected 12 slide positions."))?;
        if positions
            .iter()
            .enumerate()
            .any(|(i, p)| p.slot.number != i as u32 + 1)
        {
            return Err(io::Error::other("The holder positions are out of order."));
        }
        // Inspect both layouts on the file-loading thread. An ambiguous strip
        // must not prevent the operator from reviewing slides or whole lanes.
        let ppi = if frame.width() == 880 { 150 } else { 300 };
        let negatives = holder::negatives::detect(frame, ppi).map_err(|error| error.to_string());
        if fingerprint(path)? != expected {
            return Err(io::Error::other(
                "The overview changed during inspection. Reopen it.",
            ));
        }
        Ok(Self {
            path: path.into(),
            fingerprint: expected,
            positions,
            negatives,
        })
    }
}

#[derive(Default)]
pub(super) struct Panel {
    pub(super) overview: Option<Overview>,
    // Keep positive thumbnails even when the operator switches the main proof.
    texture: Option<TextureHandle>,
    pub(super) pending: Option<(PathBuf, Names)>,
    pub(super) dialog: Option<Dialog>,
}

pub(super) struct Names {
    prefix: String,
    first: u32,
}

impl Names {
    fn holder_prefix(&self) -> String {
        format!("{} - Holder", self.prefix.trim())
    }

    fn edit(&mut self, ui: &mut Ui, scanning: bool) -> bool {
        ui.horizontal_wrapped(|ui| {
            ui.label("Prefix");
            ui.add(
                egui::TextEdit::singleline(&mut self.prefix)
                    .desired_width((ui.available_width() - 172.0).max(85.0)),
            );
            ui.label("First number");
            ui.add(egui::DragValue::new(&mut self.first).range(0..=u32::MAX));
        });
        let name = naming::filename(&self.prefix, self.first).and_then(|name| {
            if scanning {
                naming::filename(&self.holder_prefix(), self.first)
            } else {
                Ok(name)
            }
        });
        match name {
            Ok(name) => {
                let kind = if scanning { "Overview" } else { "First file" };
                ui.add(egui::Label::new(format!("{kind} · {name}")).truncate())
                    .on_hover_text(name);
                ui.small("Existing numbers are skipped.");
                true
            }
            Err(error) => {
                ui.colored_label(theme::palette(ui).error, error.to_string());
                false
            }
        }
    }
}

pub(super) struct Dialog {
    names: Names,
    ppi: u32,
    review: Option<Selection>,
}

struct Selection {
    layout: Layout,
    windows: Vec<Position>,
    checked: Vec<bool>,
    confirmed: bool,
    error: Option<String>,
}

impl Selection {
    fn suggested(positions: &[Position; 12]) -> Self {
        Self {
            layout: Layout::Slides,
            windows: Vec::new(),
            checked: positions
                .iter()
                .map(|p| p.occupancy == Occupancy::Occupied)
                .collect(),
            confirmed: false,
            error: None,
        }
    }

    // Positions in two different masks can have the same number but refer
    // to unrelated areas. Start each review with only its own suggestions.
    fn switch_layout(&mut self, layout: Layout, ppi: u32, source: &Overview) {
        if layout == Layout::Slides {
            *self = Self::suggested(&source.positions);
            return;
        }
        self.layout = layout;
        self.confirmed = false;
        self.checked.clear();
        self.windows.clear();
        self.error = None;
        let detected = layout == Layout::Negatives;
        let windows = if detected {
            source.negatives.clone()
        } else {
            templates::positions(layout, ppi).map_err(|error| error.to_string())
        };
        match windows {
            Ok(positions)
                if (1..=MAX_POSITIONS).contains(&positions.len())
                    && layout.columns() > 0
                    && positions.iter().enumerate().all(|(i, p)| {
                        p.slot.number == i as u32 + 1
                            && p.slot.area.width_um > 0
                            && p.slot.area.height_um > 0
                            && (!detected || p.occupancy == Occupancy::Occupied)
                    }) =>
            {
                self.checked.resize(positions.len(), detected);
                self.windows = positions;
            }
            Ok(_) if detected => self.error = Some("No complete color negative frames with clear boundaries were found. Review the full strip lanes instead.".into()),
            Err(error) if detected => self.error = Some(format!("Could not verify the negative frame boundaries. {error}")),
            Ok(_) => self.error = Some("This layout has no usable holder windows.".into()),
            Err(error) => self.error = Some(error),
        }
    }

    fn choose_layout(&mut self, ui: &mut Ui, ppi: u32, source: &Overview) {
        let mut layout = self.layout;
        ui.horizontal_wrapped(|ui| {
            for &option in templates::layouts() {
                ui.selectable_value(&mut layout, option, option.label());
            }
        });
        if layout != self.layout {
            self.switch_layout(layout, ppi, source);
        }
    }

    fn positions<'a>(&'a self, slides: &'a [Position; 12]) -> &'a [Position] {
        if self.layout == Layout::Slides {
            slides
        } else {
            &self.windows
        }
    }

    fn selected(&self, slides: &[Position; 12]) -> Vec<Slot> {
        self.positions(slides)
            .iter()
            .zip(&self.checked)
            .filter_map(|(p, &on)| on.then_some(p.slot))
            .collect()
    }

    fn toggle(&mut self, i: usize) {
        self.checked[i] = !self.checked[i];
        self.confirmed = false;
    }

    fn grid(
        &mut self,
        ui: &mut Ui,
        slides: &[Position; 12],
        texture: &TextureHandle,
        physical_mm: egui::Vec2,
    ) {
        let p = theme::palette(ui);
        let positions = self.positions(slides);
        let columns = self.layout.columns().min(positions.len());
        if positions.is_empty() || columns == 0 {
            return;
        }
        let rows = positions.len().div_ceil(columns);
        let width = ((ui.available_width() - (columns - 1) as f32 * ui.spacing().item_spacing.x)
            / columns as f32)
            .floor();
        let height = (240. / rows as f32).clamp(54., 226.);
        let mut toggle = None;
        for (row_index, row) in positions.chunks(columns).enumerate() {
            ui.horizontal(|ui| {
                for (column, position) in row.iter().enumerate() {
                    let i = row_index * columns + column;
                    let number = position.slot.number;
                    let on = self.checked[i];
                    let label = if self.layout == Layout::Slides {
                        match position.occupancy {
                            Occupancy::Empty => "Empty",
                            Occupancy::Occupied => "Slide",
                            Occupancy::Review => "Review",
                        }
                    } else if self.layout == Layout::Negatives {
                        "Frame"
                    } else {
                        "Review"
                    };
                    let area = position.slot.area;
                    let response = ui.add_sized(
                        vec2(width, height),
                        egui::Button::selectable(on, "").frame(false),
                    );
                    let title = format!("{number} · {label}");
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, &title)
                    });
                    let rect = response.rect;
                    let painter = ui.painter();
                    let active = on || response.hovered() || response.has_focus();
                    painter.rect(
                        rect,
                        5,
                        if on { p.tint } else { p.canvas },
                        (
                            if on { 2. } else { 1. },
                            if active { p.accent } else { p.line },
                        ),
                        egui::StrokeKind::Inside,
                    );
                    let mut bounds = rect.shrink(5.);
                    let stacked = rect.width() < 86.;
                    if stacked {
                        bounds.max.y -= 18.;
                    } else {
                        bounds.max.x -= 51.;
                    }
                    let (image, uv) = thumbnail(bounds, area, physical_mm);
                    painter.image(texture.id(), image, uv, Color32::WHITE);
                    let x = bounds.right() + 5.;
                    let mark = if on { "✓" } else { "" };
                    painter.text(
                        if stacked {
                            rect.center_bottom() - vec2(0., 13.)
                        } else {
                            pos2(x, rect.center().y - 9.)
                        },
                        if stacked {
                            egui::Align2::CENTER_CENTER
                        } else {
                            egui::Align2::LEFT_CENTER
                        },
                        format!("{number:02} {mark}"),
                        egui::FontId::proportional(14.),
                        if on { p.accent } else { p.ink },
                    );
                    if !stacked {
                        painter.text(
                            pos2(x, rect.center().y + 9.),
                            egui::Align2::LEFT_CENTER,
                            label,
                            egui::FontId::proportional(11.),
                            p.muted,
                        );
                    }
                    let hint = if self.layout == Layout::Slides {
                        format!(
                            "{title} · {:.1}% bright pixels in the center",
                            position.bright_percent
                        )
                    } else {
                        format!(
                            "{title} · {:.2} × {:.2} mm",
                            area.width_um as f32 / 1000.,
                            area.height_um as f32 / 1000.
                        )
                    };
                    if response.on_hover_text(hint).clicked() {
                        toggle = Some(i);
                    }
                }
            });
        }
        if let Some(i) = toggle {
            self.toggle(i);
        }
    }
}

// Fit the complete opening into its cell. A long film channel and a square
// slide mount share the same overview texture and physical coordinate system.
fn thumbnail(
    bounds: egui::Rect,
    area: silvercraft::ScanArea,
    physical_mm: egui::Vec2,
) -> (egui::Rect, egui::Rect) {
    let origin = vec2(area.x_um as f32, area.y_um as f32) / 1000.;
    let size = vec2(area.width_um as f32, area.height_um as f32) / 1000.;
    let uv = egui::Rect::from_min_size((origin / physical_mm).to_pos2(), size / physical_mm);
    let scale = (bounds.width() / size.x).min(bounds.height() / size.y);
    (
        egui::Rect::from_center_size(bounds.center(), size * scale),
        uv,
    )
}

impl Workspace {
    fn slide_names(&self) -> Names {
        Names {
            prefix: self.folder_settings.filename_prefix.clone(),
            first: self.folder_settings.next_number,
        }
    }

    fn slide_resolutions(&self) -> Vec<u32> {
        self.scanner
            .as_ref()
            .map(|s| s.holder_overview_resolutions())
            .unwrap_or_default()
    }

    fn current_overview(&self) -> Option<&Overview> {
        self.slides
            .overview
            .as_ref()
            .filter(|o| self.selected_path() == Some(o.path.as_path()))
    }

    pub(super) fn install_slides(&mut self, overview: Option<io::Result<Overview>>) {
        let pending = self.slides.pending.take();
        self.slides = Panel::default();
        match overview {
            Some(Ok(overview)) => {
                self.slides.texture = Some(self.texture.clone());
                self.slides.overview = Some(overview);
                if let Some((path, names)) = pending
                    && self.selected_path() == Some(path.as_path())
                {
                    self.review_slides(names);
                }
            }
            Some(Err(error)) => self
                .status
                .push_str(&format!(" · Cannot inspect holder. {error}")),
            None if pending.is_some() => self
                .status
                .push_str(" · Reopen the original holder overview."),
            None => {}
        }
    }

    fn review_slides(&mut self, names: Names) {
        if let (Some(overview), Some(recipe)) = (self.current_overview(), &self.saved_recipe) {
            self.slides.dialog = Some(Dialog {
                names,
                ppi: recipe.resolution_ppi,
                review: Some(Selection::suggested(&overview.positions)),
            });
        }
    }

    pub(super) fn slide_actions(&mut self, ui: &mut Ui) {
        let scan = if self.mode == Mode::Capture {
            self.slide_resolutions().into_iter().next()
        } else {
            None
        };
        let review = matches!(self.mode, Mode::Inspect | Mode::Capture | Mode::Export)
            && self.current_overview().is_some();
        if scan.is_none() && !review {
            return;
        }
        ui.separator();
        let width = if scan.is_some() && review { 159. } else { 82. };
        ribbon::group(ui, TITLE, width, |ui| {
            if let Some(ppi) = scan {
                let enabled = self.can_capture() && self.folder.is_some();
                if ribbon::action(ui, ribbon::Icon::Scan, "Scan holder…", enabled, false)
                    .on_disabled_hover_text(
                        "Set a scan folder and wait for the current operation to finish.",
                    )
                    .clicked()
                {
                    self.slides.dialog = Some(Dialog {
                        names: self.slide_names(),
                        ppi,
                        review: None,
                    });
                }
            }
            if review
                && ribbon::action(
                    ui,
                    ribbon::Icon::Inspect,
                    "Review…",
                    self.operation.is_none(),
                    false,
                )
                .clicked()
            {
                self.review_slides(self.slide_names());
            }
        });
    }

    fn scan_holder(&mut self, ctx: &egui::Context, names: Names, ppi: u32) {
        if !self.can_capture() || !self.slide_resolutions().contains(&ppi) {
            return;
        }
        let (Some(scanner), Some(folder)) = (self.scanner.clone(), self.folder.clone()) else {
            return;
        };
        self.start_operation(
            ctx,
            &format!("Scanning the full film holder at {ppi} ppi…"),
            move || {
                let (reserved, _) =
                    naming::CapturePath::reserve(&folder, &names.holder_prefix(), names.first)?;
                scanner.scan_holder_overview(&reserved.0, ppi)?;
                Ok(Operation::SlideOverview(reserved.0.clone(), names))
            },
        );
    }

    fn export_slides(&mut self, ctx: &egui::Context, names: Names, review: Selection) {
        let Some(source) = self.current_overview() else {
            return;
        };
        let slots = review.selected(&source.positions);
        if !review.confirmed || slots.is_empty() || self.operation.is_some() {
            return;
        }
        let path = source.path.clone();
        let expected = source.fingerprint;
        let folder = destination(&path);
        self.start_operation(
            ctx,
            "Checking the overview and exporting RGB16 TIFFs…",
            move || {
                holder::export_slots_checked(
                    &path,
                    &folder,
                    &names.prefix,
                    names.first,
                    &slots,
                    &expected,
                )
                .map(Operation::SlidesExported)
            },
        );
    }

    pub(super) fn finish_slides(&mut self, outcome: holder::Outcome) {
        let count = outcome.saved.len();
        let files = if count == 1 { "TIFF" } else { "TIFFs" };
        self.status = format!("Saved and verified {count} {files}");
        if let Some(stop) = outcome.stop {
            self.status.push_str(&format!(" · Export stopped. {stop}"));
        }
        for saved in outcome.saved {
            let files = if self.folder.as_deref() == saved.path.parent() {
                &mut self.files
            } else {
                &mut self.loose_files
            };
            if !files.contains(&saved.path) {
                files.push(saved.path);
            }
        }
        self.files.sort();
    }
}

fn destination(path: &Path) -> PathBuf {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .to_path_buf()
}

impl Workspace {
    pub(super) fn show_slides(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.slides.dialog.take() else {
            return;
        };
        let reviewing = dialog.review.is_some();
        let overview = self.current_overview().zip(self.slides.texture.as_ref());
        let resolutions = self.slide_resolutions();
        if self.operation.is_some()
            || if reviewing {
                overview.is_none()
            } else {
                self.folder.is_none() || !resolutions.contains(&dialog.ppi)
            }
        {
            return;
        }
        let mut accept = false;
        let mut cancel = false;
        let size = ctx.content_rect().size();
        let frame = egui::Frame::window(&ctx.global_style())
            .corner_radius(10)
            .inner_margin(14);
        let response = egui::Modal::new(egui::Id::new("slide-holder")).frame(frame).show(ctx, |ui| {
            ui.set_width((size.x - 52.).clamp(295., if reviewing { 492. } else { 418. }));
            let p = theme::palette(ui);
            ui.heading(TITLE);
            ui.separator();
            let valid = egui::ScrollArea::vertical()
                .id_salt(("slide-options", reviewing))
                .auto_shrink([false, true])
                .max_height((size.y - 148.).clamp(72., 540.))
                .show(ui, |ui| {
                    let ready = if let (Some(selection), Some((source, texture))) = (&mut dialog.review, overview) {
                        let label = if self.histogram.synthetic { "Synthetic overview" } else { "Overview" };
                        ui.add(egui::Label::new(RichText::new(format!("{label} · {} ppi · {}",
                            dialog.ppi, display_name(&source.path))).strong().color(p.accent)).truncate())
                            .on_hover_text(source.path.display().to_string());
                        ui.small("Select the holder layout used for this scan.");
                        selection.choose_layout(ui, dialog.ppi, source);
                        if let Some(error) = &selection.error {
                            ui.colored_label(p.error, error);
                            return false;
                        }
                        if selection.layout == Layout::Slides {
                            ui.small("Likely slides are selected. Check each opening, including those marked Review or Empty.");
                        } else if selection.layout == Layout::Negatives {
                            ui.small("Detected frames are selected from top to bottom on each strip, starting on the left. Check the edges and deselect any frames to skip.");
                        } else {
                            ui.small("Select each window manually. Continuous strip windows export the entire strip in one TIFF, including all frames.");
                        }
                        let mm = vec2(self.frame.width() as f32, self.frame.height() as f32)
                            * (25.4 / dialog.ppi as f32);
                        selection.grid(ui, &source.positions, texture, mm);
                        ui.checkbox(&mut selection.confirmed, "I checked the layout and selected positions.");
                        ui.small("One RGB16 TIFF per selected position, in number order beside the overview. Original samples and orientation are preserved.");
                        selection.confirmed && selection.checked.contains(&true)
                    } else {
                        ui.strong("Scan the full holder");
                        ui.label("Remove the white document mat. Align the film holder with its guides and close the lid.");
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Resolution");
                            for &ppi in &resolutions {
                                ui.selectable_value(&mut dialog.ppi, ppi, format!("{ppi} ppi"));
                            }
                        });
                        ui.small("The uncropped RGB16 overview is saved first. Next, choose the holder layout and review the positions to export.");
                        if let Some(folder) = &self.folder {
                            let path = folder.display().to_string();
                            ui.add(egui::Label::new(path.as_str()).truncate()).on_hover_text(path.as_str());
                        }
                        self.can_capture()
                    };
                    ui.separator();
                    dialog.names.edit(ui, !reviewing) && ready
                }).inner;
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                let action = if let Some(selection) = &dialog.review {
                    if selection.error.is_none() {
                        let count = selection.checked.iter().filter(|&&checked| checked).count();
                        ui.strong(format!("{count} of {} selected", selection.checked.len()));
                    }
                    match selection.layout {
                        Layout::Slides => "Export slides",
                        Layout::Negatives => "Export frames",
                        _ => "Export selection",
                    }
                } else {
                    "Scan overview"
                };
                let button = egui::Button::new(RichText::new(action).color(p.surface))
                    .fill(p.accent).min_size(vec2(102., 27.));
                accept = ui.add_enabled(valid, button).clicked();
                cancel = ui.button("Cancel").clicked();
            });
        });
        if accept {
            if let Some(selection) = dialog.review {
                self.export_slides(ctx, dialog.names, selection);
            } else {
                self.scan_holder(ctx, dialog.names, dialog.ppi);
            }
        } else if !cancel && !response.should_close() {
            self.slides.dialog = Some(dialog);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tiff::{
        encoder::{Rational, TiffEncoder, colortype},
        tags::Tag,
    };

    fn write_synthetic(path: &Path, samples: &[u16]) {
        let profile = epson_v850::controls::holder_overview_profiles()
            .into_iter()
            .find(|p| p.resolution_ppi == 150)
            .unwrap();
        let request = Recipe {
            driver_version: "0.3.0-dev.1".into(),
            firmware: "1.11".into(),
            carrier: Carrier::EpsonHolder,
            device: Some(DeviceSettings::EpsonOverview(profile)),
            resolution_ppi: 150,
            width: 880,
            height: 1455,
            strip_focus: None,
            crop_um: None,
        };
        let details = format!(
            "Generated by SilverCraft\nSynthetic Epson holder fixture. No scanner was used.\nSilverCraft capture request: {}",
            serde_json::to_string(&request).unwrap()
        );
        let mut writer = TiffEncoder::new(File::create(path).unwrap()).unwrap();
        let mut image = writer.new_image::<colortype::RGB16>(880, 1455).unwrap();
        image
            .encoder()
            .write_tag(Tag::ImageDescription, details.as_str())
            .unwrap();
        image
            .encoder()
            .write_tag(Tag::ResolutionUnit, 2u16)
            .unwrap();
        for tag in [Tag::XResolution, Tag::YResolution] {
            image
                .encoder()
                .write_tag(tag, Rational { n: 150, d: 1 })
                .unwrap();
        }
        image.write_data(samples).unwrap();
    }

    fn synthetic(path: &Path) {
        // A gradient at top left, a dark obstruction in the middle, clear elsewhere.
        let mut samples = vec![62500u16; 880 * 1455 * 3];
        for y in 205..395 {
            for x in 20..220 {
                let start = 3 * (y * 880 + x);
                samples[start..start + 3].fill(4000 + x as u16 * 100);
            }
            samples[(y * 880 + 335) * 3..(y * 880 + 545) * 3].fill(0);
        }
        write_synthetic(path, &samples);
    }

    fn result(tab: &mut Workspace) -> io::Result<Operation> {
        tab.operation
            .take()
            .unwrap()
            .recv_timeout(Duration::from_secs(30))
            .unwrap()
    }

    fn uncertain_slides() -> [Position; 12] {
        std::array::from_fn(|i| Position {
            slot: Slot {
                number: i as u32 + 1,
                area: silvercraft::ScanArea {
                    x_um: 0,
                    y_um: 0,
                    width_um: 10_000,
                    height_um: 10_000,
                },
            },
            occupancy: Occupancy::Review,
            bright_percent: 50.,
        })
    }

    #[test]
    fn switching_layouts_clears_all_manual_choices_and_requires_a_new_confirmation() {
        let mut slides = uncertain_slides();
        slides[0].occupancy = Occupancy::Occupied;
        let source = Overview {
            path: PathBuf::new(),
            fingerprint: [0; 32],
            positions: slides,
            negatives: Ok(Vec::new()),
        };
        let mut review = Selection::suggested(&slides);
        assert!(templates::layouts().len() > 1);
        for &layout in templates::layouts() {
            if matches!(layout, Layout::Slides | Layout::Negatives) {
                continue;
            }
            for ppi in [150, 300] {
                review.toggle(0);
                review.toggle(1);
                review.confirmed = true;
                review.switch_layout(layout, ppi, &source);
                let expected = templates::positions(layout, ppi).unwrap();
                assert_eq!(review.positions(&slides), expected);
                assert!(!review.confirmed && review.selected(&slides).is_empty());
                assert_eq!(review.checked.len(), expected.len());
                let last = expected.len() - 1;
                review.toggle(last);
                assert_eq!(review.selected(&slides), [expected[last].slot]);
                review.confirmed = true;
                review.switch_layout(Layout::Slides, ppi, &source);
                assert!(!review.confirmed);
                assert_eq!(review.selected(&slides), [slides[0].slot]);
            }
            review.confirmed = true;
            review.switch_layout(layout, 0, &source);
            assert!(review.error.is_some() && !review.confirmed);
            assert!(review.selected(&slides).is_empty());
            review.switch_layout(Layout::Slides, 150, &source);
            assert!(review.error.is_none());
        }
    }

    #[test]
    fn missing_boundaries_disable_only_the_negative_frame_layout() {
        let mut slides = uncertain_slides();
        slides[0].occupancy = Occupancy::Occupied;
        let frames: Vec<_> = (1..=19)
            .map(|number| {
                let mut frame = slides[0];
                frame.slot.number = number;
                frame
            })
            .collect();
        let mut review = Selection::suggested(&slides);
        for negatives in [
            Err("Ambiguous strip boundaries.".to_string()),
            Ok(Vec::new()),
            Ok(vec![slides[0]; 2]),
            Ok(vec![slides[0], slides[1]]),
            Ok(frames.clone()),
        ] {
            let source = Overview {
                path: PathBuf::new(),
                fingerprint: [0; 32],
                positions: slides,
                negatives,
            };
            review.confirmed = true;
            review.switch_layout(Layout::Negatives, 300, &source);
            assert!(review.error.as_ref().unwrap().contains("boundaries"));
            assert!(!review.confirmed && review.selected(&slides).is_empty());
            review.switch_layout(Layout::Strips, 300, &source);
            assert!(review.error.is_none() && review.checked == [false; 3]);
            review.switch_layout(Layout::Slides, 300, &source);
            assert!(!review.confirmed && review.error.is_none());
            assert_eq!(review.selected(&slides), [slides[0].slot]);
        }
        for n in [1, 18] {
            let source = Overview {
                path: PathBuf::new(),
                fingerprint: [0; 32],
                positions: slides,
                negatives: Ok(frames[..n].to_vec()),
            };
            review.confirmed = true;
            review.switch_layout(Layout::Negatives, 300, &source);
            assert!(!review.confirmed && review.error.is_none());
            assert_eq!(review.selected(&slides).len(), n);
        }
    }

    #[test]
    fn thumbnails_keep_full_window_proportions_and_sample_the_right_region() {
        let bounds = egui::Rect::from_min_size(pos2(40., 50.), vec2(94., 216.));
        let mm = vec2(149.0, 246.4);
        for (width_um, height_um) in [(27_000, 228_000), (38_000, 38_000), (118_000, 40_000)] {
            let area = silvercraft::ScanArea {
                x_um: 10_000,
                y_um: 11_000,
                width_um,
                height_um,
            };
            let (image, uv) = thumbnail(bounds, area, mm);
            assert!(bounds.expand(0.001).contains_rect(image));
            let ratio = width_um as f32 / height_um as f32;
            assert!((image.width() / image.height() - ratio).abs() < 0.001);
            assert!((uv.left() * mm.x - 10.).abs() < 0.001);
            assert!((uv.top() * mm.y - 11.).abs() < 0.001);
            assert!((uv.width() * mm.x - width_um as f32 / 1000.).abs() < 0.001);
            assert!((uv.height() * mm.y - height_um as f32 / 1000.).abs() < 0.001);
        }
    }

    #[test]
    fn narrow_contact_sheet_requires_an_individual_click_for_each_uncertain_slot() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let tab = Workspace::new(&ctx, Default::default());
        let positions = uncertain_slides();
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            ctx.set_theme(theme);
            let mut selection = Selection::suggested(&positions);
            let input = |events| egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(310., 310.),
                )),
                events,
                ..Default::default()
            };
            let mut draw = |events| {
                ctx.run_ui(input(events), |ui| {
                    selection.grid(ui, &positions, &tab.texture, vec2(10., 10.));
                })
            };
            let output = draw(Vec::new());
            let targets = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == "Review" => {
                        Some(t.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            output.drop_without_applying_deltas();
            assert_eq!(targets.len(), 12);
            assert!(targets[1].x > targets[0].x && targets[3].y > targets[0].y);
            let pos = targets[10];
            for pressed in [true, false] {
                draw(vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ])
                .drop_without_applying_deltas();
            }
            assert_eq!(selection.selected(&positions), [positions[10].slot]);
            assert!(!selection.confirmed);
        }
    }

    fn choose_and_toggle_first(
        ctx: &egui::Context,
        tab: &Workspace,
        review: &mut Selection,
        layout: Layout,
        cell_label: &str,
    ) {
        let source = tab.current_overview().unwrap();
        let slides = &source.positions;
        let mm = vec2(880., 1455.) * (25.4 / 150.);
        let texture = tab.slides.texture.as_ref().unwrap();
        let mut draw = |events| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(310., 440.),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    review.choose_layout(ui, 150, source);
                    review.grid(ui, slides, texture, mm);
                },
            )
        };
        for label in [layout.label(), cell_label] {
            let output = draw(Vec::new());
            let target = output.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            });
            output.drop_without_applying_deltas();
            let pos = target.unwrap_or_else(|| panic!("Missing control {label}"));
            for pressed in [true, false] {
                draw(vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ])
                .drop_without_applying_deltas();
            }
        }
        assert_eq!(review.layout, layout);
    }

    #[test]
    fn operator_can_select_one_whole_strip_window_and_export_its_original_samples() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic-overview.tiff");
        synthetic(&path);
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut tab = Workspace::new(&ctx, Default::default());
        tab.open_test_file(&ctx, path);
        let source = tab.current_overview().unwrap();
        let slides = &source.positions;
        let mut review = Selection::suggested(slides);
        let layout = templates::layouts()
            .iter()
            .copied()
            .find(|&layout| {
                layout != Layout::Slides
                    && templates::positions(layout, 150).is_ok_and(|slots| {
                        slots.len() == 3
                            && slots
                                .iter()
                                .all(|p| p.slot.area.height_um > 5 * p.slot.area.width_um)
                    })
            })
            .expect("measured three-lane holder");
        let expected = templates::positions(layout, 150).unwrap()[0].slot;
        choose_and_toggle_first(&ctx, &tab, &mut review, layout, "Review");
        assert_eq!(review.selected(slides), [expected]);
        assert!(!review.confirmed);
        review.confirmed = true;
        tab.export_slides(&ctx, tab.slide_names(), review);
        let Operation::SlidesExported(result) = result(&mut tab).unwrap() else {
            panic!()
        };
        assert!(result.stop.is_none());
        assert_eq!(result.saved.len(), 1);
        assert_original_crop(&tab, &result.saved[0].path, expected.area);
    }

    fn assert_original_crop(tab: &Workspace, path: &Path, area: silvercraft::ScanArea) {
        let crop = silvercraft::open_rgb16_tiff(path).unwrap();
        let left = area.x_um * 150 / 25_400;
        let top = area.y_um * 150 / 25_400;
        let right = ((area.x_um + area.width_um) * 150).div_ceil(25_400);
        let bottom = ((area.y_um + area.height_um) * 150).div_ceil(25_400);
        assert_eq!((crop.width(), crop.height()), (right - left, bottom - top));
        for (row, samples) in crop
            .samples()
            .chunks_exact(crop.width() as usize * 3)
            .enumerate()
        {
            let start = ((top as usize + row) * tab.frame.width() as usize + left as usize) * 3;
            assert_eq!(samples, &tab.frame.samples()[start..start + samples.len()]);
        }
    }

    #[test]
    fn negative_frames_are_opt_in_and_exported_in_lane_order_after_review() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic-negative-strips.tiff");
        let mut data = vec![u16::MAX; 880 * 1455 * 3];
        // Two exposures in the left lane, one on the right, no center film.
        for (columns, top, count) in [(12..159, 130, 2), (723..868, 320, 1)] {
            for y in top..top + count * 222 + 10 {
                for x in columns.clone() {
                    let at = (y * 880 + x) * 3;
                    let pixel = if (y - top) % 222 < 10 {
                        [46_000, 30_000, 21_000]
                    } else {
                        [30_000, 10_000 + (x % 100) as u16 * 100, 12_000]
                    };
                    data[at..at + 3].copy_from_slice(&pixel);
                }
            }
        }
        write_synthetic(&path, &data);
        drop(data);
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut tab = Workspace::new(&ctx, Default::default());
        tab.open_test_file(&ctx, path);
        tab.review_slides(tab.slide_names());
        let mut review = tab.slides.dialog.take().unwrap().review.unwrap();
        assert_eq!(review.layout, Layout::Slides);
        let source = tab.current_overview().unwrap();
        let frames = source.negatives.as_ref().unwrap();
        assert_eq!(frames.len(), 3);
        let areas = frames.iter().map(|p| p.slot.area).collect::<Vec<_>>();
        assert!(areas[0].y_um < areas[1].y_um && areas[1].x_um < areas[2].x_um);
        review.confirmed = true;
        choose_and_toggle_first(&ctx, &tab, &mut review, Layout::Negatives, "Frame");
        assert_eq!(review.positions(&source.positions), frames);
        assert_eq!(
            review.selected(&source.positions),
            [frames[1].slot, frames[2].slot]
        );
        assert!(!review.confirmed);
        review.confirmed = true;
        tab.export_slides(&ctx, tab.slide_names(), review);
        let Operation::SlidesExported(result) = result(&mut tab).unwrap() else {
            panic!()
        };
        assert!(result.stop.is_none());
        assert_eq!(result.saved.len(), 2);
        for (saved, index) in result.saved.iter().zip([1, 2]) {
            assert_eq!(saved.slot, index as u32 + 1);
            assert_original_crop(&tab, &saved.path, areas[index]);
        }
    }

    #[test]
    fn offline_review_uses_positive_thumbnails_and_exports_only_the_confirmed_selection() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic-overview.tiff");
        synthetic(&path);
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut tab = Workspace::new(&ctx, Default::default());
        let before = tab.folder_settings.clone();
        assert!(tab.slide_resolutions().is_empty());
        tab.slides.pending = Some((path.clone(), tab.slide_names()));
        tab.open_test_file(&ctx, path.clone());
        assert_eq!(tab.display_label(), "Transmission");
        assert!(tab.histogram.synthetic);
        let original = tab.texture.id();
        tab.invert_preview = true;
        tab.sync_preview(&ctx);
        assert_eq!(tab.slides.texture.as_ref().unwrap().id(), original);
        assert_ne!(tab.texture.id(), original);
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            ctx.set_theme(theme);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(780., 530.),
                )),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| tab.show_slides(ui.ctx()))
                .drop_without_applying_deltas();
            assert!(tab.slides.dialog.is_some());
        }
        let dialog = tab.slides.dialog.take().unwrap();
        let mut review = dialog.review.unwrap();
        let positions = &tab.current_overview().unwrap().positions;
        assert_eq!(positions[1].occupancy, Occupancy::Review);
        assert_eq!(positions[2].occupancy, Occupancy::Empty);
        assert_eq!(review.selected(positions), [positions[0].slot]);
        review.confirmed = true;
        review.toggle(1);
        assert!(!review.confirmed);
        review.toggle(0);
        assert_eq!(review.selected(positions), [positions[1].slot]);
        review.confirmed = true;
        tab.export_slides(&ctx, dialog.names, review);
        let Operation::SlidesExported(outcome) = result(&mut tab).unwrap() else {
            panic!()
        };
        assert_eq!(outcome.saved.len(), 1);
        assert_eq!(outcome.saved[0].slot, 2);
        let slide = outcome.saved[0].path.clone();
        tab.finish_slides(outcome);
        assert!(tab.loose_files.contains(&slide));
        tab.review_slides(tab.slide_names());
        tab.open_test_file(&ctx, slide);
        assert_eq!(tab.display_label(), "Transmission");
        assert!(tab.current_overview().is_none() && tab.slides.dialog.is_none());
        assert_eq!(tab.folder_settings, before);
    }

    #[test]
    fn replacing_the_reviewed_file_blocks_export_even_at_the_same_path() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic-overview.tiff");
        synthetic(&path);
        let ctx = egui::Context::default();
        let mut tab = Workspace::new(&ctx, Default::default());
        tab.open_test_file(&ctx, path.clone());
        let review = Selection::suggested(&tab.current_overview().unwrap().positions);
        tab.export_slides(&ctx, tab.slide_names(), review);
        assert!(tab.operation.is_none());
        let mut review = Selection::suggested(&tab.current_overview().unwrap().positions);
        review.confirmed = true;
        // The TIFF still decodes, but its SHA-256 digest differs.
        File::options()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"changed")
            .unwrap();
        tab.export_slides(&ctx, tab.slide_names(), review);
        assert!(result(&mut tab).is_err());
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }
}
