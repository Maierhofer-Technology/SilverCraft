//! Preference pages adapted from TerraCraft's settings window.
use eframe::egui::{self, Color32, RichText, Stroke};
use serde::{Deserialize, Serialize};
use std::{
    env, fs, io,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub(super) struct Preferences {
    interface_scale_percent: u16,
    pub show_inspector: bool,
    pub positive_preview: bool,
    pub actual_pixels: bool,
    pub check_app_updates: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            interface_scale_percent: 100,
            show_inspector: true,
            positive_preview: true,
            actual_pixels: false,
            check_app_updates: true,
        }
    }
}

impl Preferences {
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

pub(super) fn preferences_path() -> io::Result<PathBuf> {
    let absolute = |name| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    #[cfg(target_os = "macos")]
    let base = absolute("HOME").map(|home| home.join("Library/Application Support"));
    #[cfg(target_os = "windows")]
    let base = absolute("APPDATA");
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let base =
        absolute("XDG_CONFIG_HOME").or_else(|| absolute("HOME").map(|home| home.join(".config")));
    base.map(|path| path.join("Maierhofer-Technology/SilverCraft/preferences.json"))
        .ok_or_else(|| io::Error::other("Cannot locate the user configuration directory."))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Workbench,
    Preview,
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

    pub fn is_open(&self) -> bool {
        self.open
    }

    fn page_contents(&mut self, ui: &mut egui::Ui) {
        match self.page {
            Page::Workbench => {
                ui.strong("Interface");
                ui.add_space(6.0);
                ui.label("Interface scale");
                ui.spacing_mut().slider_width = (ui.available_width() - 70.0).clamp(60.0, 200.0);
                ui.add(
                    egui::Slider::new(&mut self.draft.interface_scale_percent, 75..=200)
                        .suffix("%"),
                );
                ui.add_space(8.0);
                ui.checkbox(&mut self.draft.show_inspector, "Show Inspector");
                ui.checkbox(
                    &mut self.draft.check_app_updates,
                    "Check for app updates at startup",
                );
            }
            Page::Preview => {
                ui.strong("Frame preview");
                ui.add_space(6.0);
                ui.radio_value(
                    &mut self.draft.positive_preview,
                    true,
                    "Negative to positive",
                );
                ui.radio_value(&mut self.draft.positive_preview, false, "Transmission");
                ui.add_space(10.0);
                ui.strong("Image size");
                ui.radio_value(&mut self.draft.actual_pixels, false, "Fit frame");
                ui.radio_value(&mut self.draft.actual_pixels, true, "Actual pixels");
            }
        }
    }

    /// Returns newly applied preferences so the current preview can be updated.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<Preferences> {
        if !self.open {
            return None;
        }
        let mut apply = false;
        let mut cancel = false;
        let size = ctx.content_rect().size();
        let width = (size.x - 56.0).clamp(290.0, 644.0);
        let frame = egui::Frame::window(&ctx.global_style())
            .fill(Color32::from_rgb(255, 252, 248))
            .stroke(Stroke::new(1.0, Color32::from_rgb(219, 189, 163)))
            .inner_margin(16);
        let response = egui::Modal::new(egui::Id::new("silvercraft_preferences"))
            .frame(frame)
            .show(ctx, |ui| {
                let mut visuals = egui::Visuals::light();
                visuals.selection.bg_fill = Color32::from_rgb(255, 220, 188);
                visuals.selection.stroke = Stroke::new(1.0, Color32::from_rgb(120, 55, 13));
                *ui.visuals_mut() = visuals;
                ui.set_width(width);
                ui.heading("Settings");
                ui.add_space(10.0);
                // Bound the separator to the pages, as in TerraCraft's modal.
                let body_height = (size.y - 144.0).clamp(108.0, 222.0);
                ui.horizontal_top(|ui| {
                    ui.set_height(body_height);
                    ui.vertical(|ui| {
                        ui.set_width((width * 0.22).min(148.0));
                        ui.selectable_value(&mut self.page, Page::Workbench, "Workbench");
                        ui.selectable_value(&mut self.page, Page::Preview, "Preview");
                    });
                    ui.separator();
                    ui.vertical(|ui| {
                        egui::ScrollArea::vertical()
                            .max_height(body_height)
                            .show(ui, |ui| self.page_contents(ui));
                    });
                });
                if let Some(error) = &self.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("Restore defaults").clicked() {
                        self.draft = Preferences::default();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        apply = ui.button(RichText::new("Apply").strong()).clicked();
                        cancel = ui.button("Cancel").clicked();
                    });
                });
            });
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
            self.open = false;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_survive_reopening_and_respect_absent_fields() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("SilverCraft/preferences.json");
        assert_eq!(Preferences::read(&path).unwrap(), Preferences::default());
        let prefs = Preferences {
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
