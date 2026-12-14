use super::{Workspace, egui, theme};
pub(super) use silvercraft::series::{Control, Outcome, Stop};
use silvercraft::series::{Plan, scan_strip};
use std::sync::Arc;

pub(super) struct Setup {
    count: u32,
    until_stopped: bool,
    prefix: String,
    first: u32,
    pub(super) infrared: bool,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            count: 3,
            until_stopped: false,
            prefix: String::new(),
            first: 1,
            infrared: false,
        }
    }
}

pub(super) fn progress(control: &Control) -> String {
    progress_text(control.completed(), control.total, &control.activity())
}

fn progress_text(saved: u32, total: Option<u32>, activity: &str) -> String {
    let count = match total {
        Some(1) => format!("{saved} of 1 frame saved"),
        Some(total) => format!("{saved} of {total} frames saved"),
        None if saved == 1 => "1 frame saved".into(),
        None => format!("{saved} frames saved"),
    };
    match activity.trim() {
        "" => count,
        phase => format!("{phase} · {count}"),
    }
}

impl Setup {
    pub(super) fn for_folder(prefix: &str, first: u32) -> Self {
        Self {
            prefix: prefix.to_owned(),
            first,
            ..Default::default()
        }
    }

    fn examples(&self) -> std::io::Result<Vec<String>> {
        let last = if self.until_stopped {
            self.first.saturating_add(2)
        } else {
            self.first.checked_add(self.count - 1).ok_or_else(|| {
                std::io::Error::other("Choose a lower first number or fewer frames.")
            })?
        };
        (self.first..=last)
            .take(3)
            .map(|n| silvercraft::naming::filename(&self.prefix, n))
            .collect()
    }

    fn options(&mut self, ui: &mut egui::Ui, infrared_available: bool) -> bool {
        ui.spacing_mut().item_spacing.y = 7.0;
        ui.horizontal_wrapped(|ui| {
            ui.radio_value(&mut self.until_stopped, false, "Frame count");
            ui.add_enabled(
                !self.until_stopped,
                egui::DragValue::new(&mut self.count).range(1..=u32::MAX),
            );
            ui.add_space(6.0);
            ui.radio_value(&mut self.until_stopped, true, "Until stopped");
        });
        if self.until_stopped {
            ui.label("Choose Stop series before the film leaves the rollers. The scanner cannot reliably detect the end of the strip.");
        } else {
            ui.label("Only saved frames count. The film stays on the last requested frame.");
        }
        ui.separator();
        if infrared_available {
            ui.checkbox(&mut self.infrared, "Include infrared for every frame");
            if self.infrared {
                ui.small("Full frame · 1,250 ppi · Focus 1 · RGB16 and IR16 in one TIFF. Both planes are verified before advancing.");
            }
            ui.separator();
        }
        ui.strong("File names");
        ui.horizontal_wrapped(|ui| {
            ui.label("Prefix");
            ui.add(
                egui::TextEdit::singleline(&mut self.prefix)
                    .desired_width((ui.available_width() - 172.0).max(130.0)),
            );
            ui.label("First number");
            ui.add(egui::DragValue::new(&mut self.first).range(0..=u32::MAX));
        });
        let names = self.examples();
        match &names {
            Ok(names) => {
                ui.small("Examples · One TIFF per frame. Occupied numbers are skipped.");
                for name in names {
                    ui.add(egui::Label::new(egui::RichText::new(name).monospace()).truncate())
                        .on_hover_text(name);
                }
            }
            Err(error) => {
                ui.colored_label(ui.visuals().error_fg_color, error.to_string());
            }
        }
        ui.separator();
        ui.strong("Optical positioning");
        ui.label("SilverCraft finds the first full frame in preview scans. The transport index cannot confirm alignment. An unclear leading edge stops the series.");
        ui.label("If the series starts at index 0, SilverCraft can advance up to 2 extra frames. Each advance requires a preview showing blank leader.");
        ui.label("SilverCraft can adjust each frame forward up to 4 times, with a total limit of 240 fine steps per frame. It checks the image after each move.");
        ui.label(
            egui::RichText::new("Watch the film throughout the scan. Stop series lets the current operation finish. SilverCraft sends no eject command.")
                .color(theme::palette(ui).muted),
        );
        names.is_ok()
    }
}

impl Workspace {
    fn start_series(&mut self, ctx: &egui::Context, count: Option<u32>) {
        if !self.can_start_series() {
            return;
        }
        let (Some(scanner), Some(folder)) = (self.scanner.clone(), self.folder.clone()) else {
            return;
        };
        let prefix = self.folder_settings.filename_prefix.clone();
        let first_number = self.folder_settings.next_number;
        let focus = self.capture_focus();
        let options = self.scan_options();
        let control = Arc::new(Control::new(count));
        self.series = Some(Arc::clone(&control));
        let progress = ctx.clone();
        self.start_operation(ctx, "Scanning 35 mm color negatives…", move || {
            let plan = Plan {
                folder: &folder,
                prefix: &prefix,
                first_number,
                focus,
                options,
            };
            scan_strip(&scanner, plan, &control, || progress.request_repaint())
                .map(super::Operation::SeriesFinished)
        });
    }

    pub(super) fn show_series_setup(&mut self, ctx: &egui::Context) {
        let Some(mut setup) = self.series_setup.take() else {
            return;
        };
        let mut start = false;
        let mut cancel = false;
        let size = ctx.content_rect().size();
        let frame = egui::Frame::window(&ctx.global_style())
            .corner_radius(10)
            .inner_margin(16);
        let response = egui::Modal::new(egui::Id::new("capture-series"))
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_width((size.x - 56.0).clamp(270.0, 448.0));
                let p = theme::palette(ui);
                ui.heading("Scan film series");
                ui.label(
                    egui::RichText::new("Full-frame 35 mm color negatives")
                        .strong()
                        .color(p.accent),
                );
                ui.separator();
                let valid = egui::ScrollArea::vertical()
                    .id_salt("series-options")
                    .auto_shrink([false, true])
                    .max_height((size.y - 162.0).clamp(72.0, 540.0))
                    .show(ui, |ui| {
                        setup.options(
                            ui,
                            self.scanner.as_ref().is_some_and(|s| s.supports_infrared()),
                        )
                    })
                    .inner;
                ui.separator();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let button =
                        egui::Button::new(egui::RichText::new("Start series").color(p.surface))
                            .fill(p.accent)
                            .min_size(egui::vec2(96.0, 28.0));
                    start = ui
                        .add_enabled(valid && self.can_start_series(), button)
                        .clicked();
                    cancel = ui.button("Cancel").clicked();
                });
            });
        if start {
            self.capture_infrared = setup.infrared;
            self.folder_settings.filename_prefix = setup.prefix;
            self.folder_settings.next_number = setup.first;
            self.start_series(ctx, (!setup.until_stopped).then_some(setup.count));
        } else if !cancel && !response.should_close() {
            self.series_setup = Some(setup);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_uses_folder_naming_and_guards_the_number_range() {
        let mut setup = Setup::for_folder("Verona -", 999);
        setup.count = 2;
        assert_eq!(
            setup.examples().unwrap(),
            ["Verona - 999.tiff", "Verona - 1000.tiff"]
        );
        setup.first = u32::MAX;
        assert!(setup.examples().is_err());
        setup.until_stopped = true;
        assert_eq!(setup.examples().unwrap().len(), 1);
        setup.prefix = "../invalid".into();
        assert!(setup.examples().is_err());
    }

    #[test]
    fn setup_defaults_to_a_count_and_progress_handles_unknown_lengths() {
        let setup = Setup::default();
        assert!(!setup.until_stopped);
        assert!(setup.count > 0);
        assert_eq!(progress(&Control::new(None)), "0 frames saved");
        assert_eq!(progress(&Control::new(Some(48))), "0 of 48 frames saved");
    }

    #[test]
    fn optical_activity_is_separate_from_saved_frame_count() {
        assert_eq!(
            progress_text(0, Some(3), "Finding frame edge"),
            "Finding frame edge · 0 of 3 frames saved"
        );
        assert_eq!(
            progress_text(1, None, "Checking alignment"),
            "Checking alignment · 1 frame saved"
        );
        assert_eq!(progress_text(1, Some(1), ""), "1 of 1 frame saved");
    }

    #[test]
    fn series_dialog_keeps_the_footer_in_view_in_both_themes() {
        for appearance in [egui::Theme::Light, egui::Theme::Dark] {
            for scale in [1.0, 2.0] {
                let ctx = egui::Context::default();
                theme::install(&ctx);
                ctx.set_theme(appearance);
                let mut tab = Workspace::new(&ctx, Default::default());
                tab.series_setup = Some(Setup {
                    until_stopped: true,
                    ..Setup::default()
                });
                let screen =
                    egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(780.0, 530.0) / scale);
                for _ in 0..3 {
                    ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(screen),
                            ..Default::default()
                        },
                        |_| {
                            tab.show_series_setup(&ctx);
                        },
                    )
                    .drop_without_applying_deltas();
                }
                let rect = ctx
                    .memory(|m| m.area_rect(egui::Id::new("capture-series")))
                    .unwrap();
                assert!(
                    screen.contains_rect(rect),
                    "{screen:?} must contain {rect:?}"
                );
            }
        }
    }
}
