//! Preference pages adapted from TerraCraft's settings window.
use super::{Carrier, packages::Packages, positive_original, ribbon, theme};
use eframe::egui::{self, Align2, FontId, Rect, RichText, Stroke, Ui, pos2, vec2};
use serde::{Deserialize, Serialize};
use silvercraft::driver_packages::Driver;
use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Appearance {
    System,
    Light,
    Dark,
}

impl Appearance {
    fn apply(self, ctx: &egui::Context) {
        ctx.set_theme(match self {
            Self::System => egui::ThemePreference::System,
            Self::Light => egui::ThemePreference::Light,
            Self::Dark => egui::ThemePreference::Dark,
        });
        ctx.request_repaint();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub(super) struct Preferences {
    appearance: Appearance,
    interface_scale_percent: u16,
    pub show_inspector: bool,
    pub positive_preview: bool,
    pub actual_pixels: bool,
    pub check_app_updates: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            appearance: Appearance::System,
            interface_scale_percent: 100,
            show_inspector: true,
            positive_preview: true,
            actual_pixels: false,
            check_app_updates: true,
        }
    }
}

impl Preferences {
    pub(super) fn invert_frame(self, carrier: Option<Carrier>) -> bool {
        self.positive_preview && !positive_original(carrier)
    }

    fn read(path: &Path) -> io::Result<Self> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        let prefs: Self = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
        if !(75..=200).contains(&prefs.interface_scale_percent) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Interface scale must be between 75% and 200%.",
            ));
        }
        Ok(prefs)
    }

    fn write(self, path: &Path) -> io::Result<()> {
        let directory = path
            .parent()
            .ok_or_else(|| io::Error::other("Missing preferences directory"))?;
        fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer_pretty(&mut file, &self).map_err(io::Error::other)?;
        file.write_all(b"\n")?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }

    fn apply_scale(self, ctx: &egui::Context) {
        ctx.set_zoom_factor(f32::from(self.interface_scale_percent) / 100.0);
    }
}

fn preferences_path() -> io::Result<PathBuf> {
    silvercraft::driver_packages::data_folder().map(|directory| directory.join("preferences.json"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Workbench,
    Preview,
    Drivers,
    Updates,
}

pub(super) struct Settings {
    applied: Preferences,
    draft: Preferences,
    page: Page,
    open: bool,
    error: Option<String>,
}

impl Settings {
    pub fn load(ctx: &egui::Context) -> Self {
        let (applied, error) = match preferences_path().and_then(|path| Preferences::read(&path)) {
            Ok(prefs) => (prefs, None),
            Err(error) => (
                Preferences::default(),
                Some(format!("Could not load preferences. {error}")),
            ),
        };
        theme::install(ctx);
        applied.appearance.apply(ctx);
        applied.apply_scale(ctx);
        Self {
            applied,
            draft: applied,
            page: Page::Workbench,
            open: false,
            error,
        }
    }

    pub fn preferences(&self) -> Preferences {
        self.applied
    }

    pub fn open(&mut self) {
        self.draft = self.applied;
        self.open = true;
    }

    pub fn open_drivers(&mut self, packages: &mut Packages, driver: Option<Driver>) {
        self.open();
        self.page = Page::Drivers;
        packages.filter_drivers(driver);
    }

    pub fn open_updates(&mut self, ctx: &egui::Context, packages: &mut Packages) {
        self.open();
        self.page = Page::Updates;
        packages.open_updates(ctx);
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    fn pages(&mut self, ui: &mut Ui, packages: &mut Packages, compact: bool) {
        let width = if compact {
            (ui.available_width() - ui.spacing().item_spacing.x * 3.) / 4.
        } else {
            116.
        };
        for (page, label) in [
            (Page::Workbench, "Workbench"),
            (Page::Preview, "Preview"),
            (Page::Drivers, "Drivers"),
            (Page::Updates, "Updates"),
        ] {
            let selected = self.page == page;
            let response = ui.add_sized([width, 30.0], egui::Button::selectable(selected, label));
            if selected {
                let from = response.rect.left_center() + vec2(3.0, -8.0);
                ui.painter().line_segment(
                    [from, from + vec2(0.0, 16.0)],
                    (3.0, theme::palette(ui).accent),
                );
            }
            if response.clicked() {
                if page == Page::Drivers {
                    packages.filter_drivers(None);
                }
                self.page = page;
            }
        }
    }

    fn page_contents(
        &mut self,
        ui: &mut Ui,
        height: f32,
        packages: &mut Packages,
        can_update: bool,
    ) {
        egui::ScrollArea::vertical()
            .id_salt(("settings-page", self.page as u8))
            .max_height(height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 7.0;
                match self.page {
                    Page::Drivers => packages.show_drivers(ui),
                    Page::Updates => packages.show_updates(ui, can_update),
                    Page::Workbench => {
                        ui.strong("Appearance");
                        appearance_picker(ui, &mut self.draft.appearance, height < 110.0);
                        ui.add_space(6.0);
                        ui.strong("Interface scale");
                        ui.spacing_mut().slider_width = (ui.available_width() - 85.0).clamp(60.0, 300.0);
                        ui.add(
                            egui::Slider::new(&mut self.draft.interface_scale_percent, 75..=200)
                                .suffix("%"),
                        );
                        ui.separator();
                        ui.checkbox(&mut self.draft.show_inspector, "Show Inspector");
                        ui.checkbox(&mut self.draft.check_app_updates, "Check for app updates at startup");
                    }
                    Page::Preview => {
                        ui.strong("Film preview");
                        ui.radio_value(&mut self.draft.positive_preview, true, "Negative to positive");
                        ui.radio_value(&mut self.draft.positive_preview, false, "Transmission");
                        ui.small("Mounted slides and paper scans open without inversion. You can invert individual frames in Inspect.");
                        ui.add_space(6.0);
                        ui.strong("Image size");
                        ui.radio_value(&mut self.draft.actual_pixels, false, "Fit frame");
                        ui.radio_value(&mut self.draft.actual_pixels, true, "Actual pixels");
                        ui.separator();
                        ui.weak("Preview settings leave the original samples and archival exports unchanged.");
                    }
                }
            });
    }

    /// Preview the draft theme. Only Apply changes the saved preferences and scale.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        packages: &mut Packages,
        can_update: bool,
    ) -> Option<Preferences> {
        if !self.open {
            return None;
        }
        let mut apply = false;
        let mut cancel = false;
        let size = ctx.content_rect().size();
        let width = (size.x - 56.0).clamp(270.0, 700.0);
        let compact = width < 510.0;
        let previous = self.draft.appearance;
        let frame = egui::Frame::window(&ctx.global_style())
            .corner_radius(10)
            .inner_margin(16);
        let response = egui::Modal::new(egui::Id::new("silvercraft_preferences"))
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_width(width);
                let p = theme::palette(ui);
                ui.horizontal(|ui| {
                    let (icon, _) = ui.allocate_exact_size(vec2(24.0, 24.0), egui::Sense::hover());
                    ribbon::paint_icon(
                        ui,
                        icon.center(),
                        22.0,
                        ribbon::Icon::Settings,
                        p.accent,
                        p.accent,
                    );
                    ui.label(RichText::new("Settings").size(21.0).strong());
                });
                ui.separator();
                let mut height = size.y - 156.0;
                if self.error.is_some() {
                    height -= 25.0;
                }
                if compact {
                    ui.horizontal(|ui| self.pages(ui, packages, true));
                    self.page_contents(
                        ui,
                        (height - 40.0).clamp(48.0, 420.0),
                        packages,
                        can_update,
                    );
                } else {
                    let height = height.clamp(80.0, 420.0);
                    ui.horizontal_top(|ui| {
                        ui.set_height(height);
                        ui.vertical(|ui| {
                            ui.set_width(124.0);
                            self.pages(ui, packages, false);
                        });
                        ui.separator();
                        ui.add_space(7.0);
                        ui.vertical(|ui| self.page_contents(ui, height, packages, can_update));
                    });
                }
                if let Some(error) = &self.error {
                    ui.add(egui::Label::new(RichText::new(error).color(p.error)).truncate())
                        .on_hover_text(error);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if matches!(self.page, Page::Drivers | Page::Updates)
                        && self.draft == self.applied
                    {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            cancel = ui
                                .add_sized([76., 28.], egui::Button::new("Close"))
                                .clicked();
                        });
                        return;
                    }
                    if ui.button("Restore defaults").clicked() {
                        self.draft = Preferences::default();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        apply = ui
                            .add(
                                egui::Button::new(RichText::new("Apply").color(p.surface))
                                    .fill(p.accent)
                                    .min_size(vec2(70.0, 28.0)),
                            )
                            .clicked();
                        cancel = ui.button("Cancel").clicked();
                    });
                });
            });
        if previous != self.draft.appearance {
            self.draft.appearance.apply(ctx);
        }
        if apply {
            match preferences_path().and_then(|path| self.draft.write(&path)) {
                Ok(()) => {
                    self.applied = self.draft;
                    self.applied.apply_scale(ctx);
                    self.open = false;
                    self.error = None;
                    return Some(self.applied);
                }
                Err(error) => self.error = Some(format!("Could not save preferences. {error}")),
            }
        } else if cancel || response.should_close() {
            self.applied.appearance.apply(ctx);
            self.open = false;
        }
        None
    }
}

/// A split preview distinguishes the system setting from either fixed appearance.
fn appearance_picker(ui: &mut Ui, current: &mut Appearance, compact: bool) {
    let p = theme::palette(ui);
    let width = ((ui.available_width() - ui.spacing().item_spacing.x * 2.0) / 3.0).min(135.0);
    ui.horizontal(|ui| {
        for (choice, label) in [
            (Appearance::System, "System"),
            (Appearance::Light, "Light"),
            (Appearance::Dark, "Dark"),
        ] {
            let selected = *current == choice;
            if compact {
                if ui
                    .add_sized([width, 26.0], egui::Button::selectable(selected, label))
                    .clicked()
                {
                    *current = choice;
                }
                continue;
            }
            let (rect, response) = ui.allocate_exact_size(vec2(width, 78.0), egui::Sense::click());
            let highlighted = response.hovered() || response.has_focus();
            let stroke = Stroke::new(
                if response.has_focus() { 2.5 } else { 1.0 },
                if selected || highlighted {
                    p.accent
                } else {
                    p.line
                },
            );
            ui.painter().rect(
                rect,
                7,
                if selected { p.tint } else { p.surface },
                stroke,
                egui::StrokeKind::Inside,
            );
            let image = Rect::from_min_max(rect.min + vec2(8.0, 8.0), rect.max - vec2(8.0, 27.0));
            let (left, right) = match choice {
                Appearance::System => (&theme::LIGHT, &theme::DARK),
                Appearance::Light => (&theme::LIGHT, &theme::LIGHT),
                Appearance::Dark => (&theme::DARK, &theme::DARK),
            };
            let (left_half, right_half) = image.split_left_right_at_fraction(0.5);
            for (canvas, side) in [(left, left_half), (right, right_half)] {
                let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(side));
                painter.rect_filled(image, 3, canvas.canvas);
                painter.rect_filled(
                    Rect::from_min_size(image.min, vec2(image.width(), 7.0)),
                    2,
                    ribbon::CHROME,
                );
                let panel =
                    Rect::from_min_max(image.min + vec2(4.0, 11.0), image.max - vec2(4.0, 4.0));
                painter.rect(
                    panel,
                    2,
                    canvas.surface,
                    (1.0, canvas.line),
                    egui::StrokeKind::Inside,
                );
                let start = panel.min + vec2(5.0, 7.0);
                painter.line_segment(
                    [start, start + vec2(panel.width() * 0.6, 0.0)],
                    (2.0, canvas.ink),
                );
                painter.line_segment(
                    [
                        start + vec2(0.0, 6.0),
                        start + vec2(panel.width() * 0.35, 6.0),
                    ],
                    (2.0, canvas.accent),
                );
            }
            let title = ui.painter().text(
                pos2(
                    rect.center().x + if selected { 6.0 } else { 0.0 },
                    rect.bottom() - 14.0,
                ),
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(13.0),
                if selected { p.accent } else { p.ink },
            );
            if selected {
                let origin = title.left_center() - vec2(10.0, 0.0);
                ui.painter().line(
                    vec![
                        origin - vec2(3.0, 0.0),
                        origin + vec2(0.0, 3.0),
                        origin + vec2(5.0, -4.0),
                    ],
                    Stroke::new(1.7, p.accent),
                );
            }
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, label)
            });
            if response.clicked() {
                *current = choice;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dialog(appearance: Appearance, page: Page) -> Settings {
        let prefs = Preferences {
            appearance,
            ..Default::default()
        };
        Settings {
            applied: prefs,
            draft: prefs,
            page,
            open: true,
            error: None,
        }
    }

    #[test]
    fn preview_page_identifies_positive_originals_without_overriding_film_settings() {
        let ctx = egui::Context::default();
        let mut settings = dialog(Appearance::Light, Page::Preview);
        let mut packages = Packages::offline(&ctx);
        let output = ctx.run_ui(Default::default(), |ui| {
            settings.page_contents(ui, 500.0, &mut packages, true);
        });
        let has_hint = output.shapes.iter().any(|shape| matches!(
            &shape.shape, egui::Shape::Text(text)
                if text.galley.text().contains("Mounted slides and paper scans open without inversion")
        ));
        output.drop_without_applying_deltas();
        assert!(has_hint);
        for enabled in [false, true] {
            settings.draft.positive_preview = enabled;
            assert!(!settings.draft.invert_frame(Some(Carrier::EpsonReflective)));
            assert!(!settings.draft.invert_frame(Some(Carrier::MountedSlide)));
            assert_eq!(
                settings.draft.invert_frame(Some(Carrier::EpsonHolder)),
                enabled
            );
            assert_eq!(
                settings.draft.invert_frame(Some(Carrier::FilmStrip)),
                enabled
            );
            assert_eq!(settings.draft.invert_frame(None), enabled);
        }
    }

    #[test]
    fn settings_fit_the_minimum_window_at_normal_and_double_scale() {
        for appearance in [Appearance::Light, Appearance::Dark] {
            for page in [Page::Workbench, Page::Preview, Page::Drivers, Page::Updates] {
                for scale in [1.0, 2.0] {
                    let ctx = egui::Context::default();
                    theme::install(&ctx);
                    appearance.apply(&ctx);
                    let mut settings = dialog(appearance, page);
                    let mut packages = Packages::offline(&ctx);
                    let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(780.0, 530.0) / scale);
                    // Allow egui's modal measurement pass to settle.
                    for _ in 0..3 {
                        let input = egui::RawInput {
                            screen_rect: Some(screen),
                            ..Default::default()
                        };
                        ctx.run_ui(input, |_| {
                            settings.show(&ctx, &mut packages, true);
                        })
                        .drop_without_applying_deltas();
                    }
                    let rect = ctx
                        .memory(|mem| mem.area_rect(egui::Id::new("silvercraft_preferences")))
                        .unwrap();
                    assert!(
                        screen.contains_rect(rect),
                        "{screen:?} must contain {rect:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn escape_restores_the_original_appearance_after_previewing_dark_mode() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut settings = dialog(Appearance::Light, Page::Workbench);
        let mut packages = Packages::offline(&ctx);
        settings.draft.appearance = Appearance::Dark;
        settings.draft.appearance.apply(&ctx);
        for _ in 0..2 {
            ctx.run_ui(Default::default(), |_| {
                settings.show(&ctx, &mut packages, true);
            })
            .drop_without_applying_deltas();
        }
        assert_eq!(ctx.theme(), egui::Theme::Dark);
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        ctx.run_ui(input, |_| {
            settings.show(&ctx, &mut packages, true);
        })
        .drop_without_applying_deltas();
        assert!(!settings.is_open());
        assert_eq!(ctx.theme(), egui::Theme::Light);
        settings.open();
        assert_eq!(settings.draft, settings.applied);
    }

    #[test]
    fn preferences_survive_reopening_and_respect_absent_fields() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("SilverCraft/preferences.json");
        assert_eq!(Preferences::read(&path).unwrap(), Preferences::default());
        let prefs = Preferences {
            appearance: Appearance::Dark,
            interface_scale_percent: 130,
            positive_preview: false,
            actual_pixels: true,
            show_inspector: false,
            check_app_updates: false,
        };
        prefs.write(&path).unwrap();
        assert_eq!(Preferences::read(&path).unwrap(), prefs);
        fs::write(&path, br#"{"show_inspector":false}"#).unwrap();
        assert_eq!(
            Preferences::read(&path).unwrap(),
            Preferences {
                show_inspector: false,
                ..Default::default()
            }
        );
        fs::write(&path, br#"{"interface_scale_percent":10}"#).unwrap();
        assert!(Preferences::read(&path).is_err());
        Preferences::default().write(&path).unwrap();
        assert_eq!(Preferences::read(&path).unwrap(), Preferences::default());
    }
}
