//! Presets belong to the workspace. Each choice resolves to explicit capture parameters.
use super::{Carrier, FrameSource, RichText, Ui, Workspace, egui, section, theme};
use silvercraft::recipes::{DeviceSettings, Recipe};

/// Keep saved 1,250 ppi positions out of the stricter single-frame profile.
pub(super) fn strip_focus_5000(available: Option<[u8; 2]>, requested: Option<u8>) -> Option<u8> {
    (available == Some([1, 8])).then_some(if requested == Some(8) { 8 } else { 1 })
}

fn strip_resolution(ppi: u32, infrared: bool, high: bool) -> bool {
    ppi == 1250 || (ppi == 5000 && high && !infrared)
}

fn epson_source_picker(ui: &mut Ui, current: Carrier) -> Carrier {
    let mut selected = current;
    section(ui, "Scan source");
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(&mut selected, Carrier::EpsonHolder, "Film holder");
        ui.selectable_value(&mut selected, Carrier::EpsonReflective, "Paper photo");
    });
    selected
}

fn paper_instructions(ui: &mut Ui) {
    ui.small("Remove the holder and fit the white document mat in the lid.");
    ui.small(
        "Place a portrait print up to 10 × 15 cm face down at the corner marker. Close the lid.",
    );
}

impl Workspace {
    fn epson_source_panel(&mut self, ui: &mut Ui) {
        let Some(scanner) = self.scanner.as_mut().filter(|s| s.can_select_paper()) else {
            return;
        };
        let selected = ui
            .add_enabled_ui(self.operation.is_none(), |ui| {
                epson_source_picker(ui, scanner.carrier)
            })
            .inner;
        if selected != scanner.carrier {
            match scanner.select_epson_source(selected) {
                Ok(()) => self.source_changed(selected),
                Err(error) => self.status = error.to_string(),
            }
        }
        if self
            .scanner
            .as_ref()
            .is_some_and(|s| s.carrier == Carrier::EpsonReflective)
        {
            paper_instructions(ui);
        }
        ui.separator();
    }

    fn source_changed(&mut self, carrier: Carrier) {
        self.folder_settings.resolution_ppi = None;
        self.folder_settings.scan_area = None;
        self.invalidate_preview();
        self.status = if carrier == Carrier::EpsonReflective {
            "Paper photo selected · Check the print position with a preview scan."
        } else {
            "Film holder selected · Remove the document mat before scanning film."
        }
        .into();
    }

    pub(super) fn recipe_panel(&mut self, ui: &mut Ui) {
        self.epson_source_panel(ui);
        let Some(scanner) = self.scanner.as_ref().filter(|s| s.capabilities.capture) else {
            return;
        };
        let standard = scanner.standard_ppi();
        let center = |ppi| {
            scanner.carrier == Carrier::EpsonHolder
                && matches!(
                    epson_v850::holder_field(ppi),
                    Ok(epson_v850::HolderField::Center35mm)
                )
        };
        let label = |value| {
            if center(value) {
                format!("{value} ppi · Center crop")
            } else if value == standard {
                format!("{value} ppi · Standard")
            } else {
                format!("{value} ppi")
            }
        };
        let options = self.scan_options();
        let strip = scanner.carrier == Carrier::FilmStrip;
        let resolutions = scanner.capture_resolutions();
        let high_focuses = scanner.high_resolution_strip_focuses();
        let high = strip && resolutions.contains(&5000) && high_focuses == Some([1, 8]);
        let mut ppi = if strip && options.infrared {
            1250
        } else {
            options.resolution_ppi
        };
        let mut exposure = options.slide_exposure_percent.unwrap_or(100);
        let previous_focus = self.capture_focus();
        let mut focus = previous_focus;
        let exposures = scanner.slide_exposures();
        let is_standard = ppi == standard
            && exposure == 100
            && focus.is_none()
            && options.area.is_none()
            && !options.infrared;
        let mut infrared = options.infrared;
        let mut reset = false;
        section(ui, "Scan recipe");
        let p = theme::palette(ui);
        ui.add_enabled_ui(self.operation.is_none(), |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(if is_standard { "Standard" } else { "Custom" }).strong().color(p.accent));
                if !is_standard {
                    reset = ui.small_button("Reset").on_hover_text("Use the standard resolution, exposure and focus for this medium and clear the output crop.").clicked();
                }
            });
            if scanner.carrier == Carrier::EpsonReflective {
                ui.label(format!("{ppi} ppi · Fixed"));
                ui.small("Reflective area · 113.79 × 165.27 mm");
                ui.small("The scan starts at the marked corner of the glass.");
            } else if resolutions.len() > 1 {
                let mut values: Vec<_> = resolutions.iter().copied()
                    .filter(|&value| !strip || strip_resolution(value, options.infrared, high))
                    .collect();
                values.sort_unstable();
                ui.label("Scan resolution");
                egui::ComboBox::from_id_salt("recipe-resolution")
                    .width(ui.available_width())
                    .selected_text(label(ppi))
                    .show_ui(ui, |ui| {
                        for value in values {
                            ui.selectable_value(&mut ppi, value, label(value));
                        }
                    });
            } else {
                ui.label(format!("{ppi} ppi"));
            }
            if scanner.carrier == Carrier::EpsonHolder {
                if center(ppi) {
                    ui.colored_label(p.accent, "Center crop · 36.58 × 24.38 mm");
                    ui.small("Only the center of the holder area is captured. Check the preview before scanning.");
                } else {
                    ui.small("Holder area · 70.44 × 86.02 mm");
                }
            }
            if ppi != 1250 && ppi != options.resolution_ppi {
                exposure = 100;
            }
            if exposures.len() > 1 && ppi == 1250 {
                ui.add_space(4.0);
                ui.label("Relative exposure");
                ui.horizontal_wrapped(|ui| {
                    for &value in exposures {
                        ui.selectable_value(&mut exposure, value, format!("{value}%"));
                    }
                });
                ui.small(if exposure == 100 { "Standard for all three channels." } else {
                    "One exposure for all channels. Check highlights in Inspect."
                });
            } else if scanner.is_mounted_slide() && !exposures.is_empty() {
                ui.small("Standard RGB exposure · 100%");
            }
            if strip && !high && self.folder_settings.resolution_ppi == Some(5000) {
                ui.small("This connection has no verified 5,000 ppi strip profile. Check the selected resolution.");
            }
            if scanner.supports_infrared() && ppi == 1250 {
                ui.checkbox(&mut infrared, "Include infrared");
                if infrared {
                    ui.small("RGB16 + IR16 in one TIFF · Full frame · Focus 1 · Exposure 100%");
                    ui.small("Applies to this session. Previous crop and focus settings are suspended.");
                    if high {
                        ui.small("Clear Include infrared to select 5,000 ppi.");
                    }
                }
            }
            if strip && ppi == 5000 {
                if high && let Some(mut position) = strip_focus_5000(high_focuses, self.folder_settings.manual_focus) {
                    ui.strong("Manual focus");
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(&mut position, 1, "1");
                        ui.selectable_value(&mut position, 8, "8");
                    });
                    focus = Some(position);
                    ui.small("Only 1 and 8 are available. Other focus settings default to 1.");
                    ui.small("A full RGB scan can take several minutes and needs over 200 MB, even with a software crop.");
                    if scanner.supports_infrared() {
                        ui.small("Select 1,250 ppi to include infrared.");
                    }
                } else {
                    ui.colored_label(p.error, "Choose a verified strip resolution.");
                }
            } else if scanner.capabilities.manual_focus && !infrared && !options.infrared {
                let mut manual = focus.is_some();
                if ui.checkbox(&mut manual,"Manual focus").changed() {
                    focus = manual.then_some(self.focus_input.clamp(1,30));
                }
                if let Some(position) = &mut focus {
                    ui.spacing_mut().slider_width = (ui.available_width() - 70.).clamp(48., 260.);
                    ui.add(egui::Slider::new(position, 1..=30).integer().show_value(true))
                        .on_hover_text("Drag the slider or click the number to type a focus position.");
                    ui.small("Applied on the next scan.");
                }
            }
        });
        if reset {
            self.capture_infrared = false;
            self.folder_settings.scan_area = None;
            self.folder_settings.resolution_ppi = None;
            if scanner.is_mounted_slide() {
                self.folder_settings.slide_exposure_percent = None;
            }
            if scanner.capabilities.manual_focus {
                self.folder_settings.manual_focus = None;
                self.focus_input = 1;
            }
        } else {
            if ppi != options.resolution_ppi {
                if center(ppi) != center(options.resolution_ppi) {
                    self.folder_settings.scan_area = None;
                }
                self.folder_settings.resolution_ppi = Some(ppi);
                if strip
                    && ppi == 5000
                    && high
                    && focus == Some(1)
                    && !matches!(self.folder_settings.manual_focus, Some(1 | 8))
                {
                    self.status =
                        "5,000 ppi selected · Manual focus set to 1. Only 1 and 8 are available."
                            .into();
                }
            }
            if exposure != options.slide_exposure_percent.unwrap_or(100) {
                self.folder_settings.slide_exposure_percent = (exposure != 100).then_some(exposure);
            }
            self.capture_infrared = infrared;
            if scanner.capabilities.manual_focus
                && !infrared
                && !options.infrared
                && (!strip || strip_resolution(ppi, false, high))
                && focus != self.folder_settings.manual_focus
            {
                self.folder_settings.manual_focus = focus;
                self.focus_input = focus.unwrap_or(1);
            }
        }
        let next = self.scan_options();
        let new_focus = self.capture_focus();
        let recipe = scanner.recipe(next, new_focus);
        if options.slide_exposure_percent != next.slide_exposure_percent
            || options.infrared != next.infrared
            || options.resolution_ppi != next.resolution_ppi
            || new_focus != previous_focus
        {
            self.invalidate_preview();
        }
        match recipe {
            Ok(request) => {
                let pixels = u64::from(request.width) * u64::from(request.height);
                ui.add_space(4.0);
                ui.monospace(format!("{} × {} px", request.width, request.height));
                let (channels, bytes) = if request.native_infrared() {
                    ("RGB16 + IR16", 8.0)
                } else {
                    ("RGB16", 6.0)
                };
                ui.small(format!(
                    "{channels} · {:.1} MiB before crop",
                    pixels as f64 * bytes / 1048576.0
                ));
                egui::CollapsingHeader::new("Capture details")
                    .id_salt("next-recipe")
                    .show(ui, |ui| details(ui, &request));
            }
            Err(error) => {
                ui.colored_label(p.error, error.to_string());
            }
        }
        ui.separator();
    }

    pub(super) fn saved_capture_details(&self, ui: &mut Ui) {
        if let (FrameSource::File(_), Some(recipe)) = (&self.source, &self.saved_recipe) {
            egui::CollapsingHeader::new("Capture request")
                .id_salt("file-recipe")
                .show(ui, |ui| details(ui, recipe));
        }
    }
}

fn details(ui: &mut Ui, recipe: &Recipe) {
    let source = match recipe.carrier {
        Carrier::EpsonHolder => "Epson dry holder",
        Carrier::EpsonReflective => "Epson reflective paper",
        Carrier::MountedSlide => "Mounted slide",
        Carrier::FilmStrip | Carrier::StripStarting => "Filmstrip",
        Carrier::ExitGate => "Film at exit",
        _ => return,
    };
    ui.strong(source);
    let ppi = f64::from(recipe.resolution_ppi);
    let channels = if recipe.native_infrared() {
        "RGB16 + IR16"
    } else {
        "RGB16"
    };
    ui.label(format!("{} ppi · {channels}", recipe.resolution_ppi));
    ui.small(format!(
        "{:.2} × {:.2} mm",
        f64::from(recipe.width) * 25.4 / ppi,
        f64::from(recipe.height) * 25.4 / ppi
    ));
    ui.small(format!("{:.2} µm per sample", 25400.0 / ppi));
    ui.small("Sampling pitch does not establish resolving power.");
    if let Some(device) = recipe.device {
        match device {
            DeviceSettings::Reflecta(settings) if recipe.carrier == Carrier::MountedSlide => {
                ui.label(format!(
                    "RGB exposure {}%",
                    settings.relative_exposure_percent
                ));
                ui.small("Requested relative to the standard scan. Channel response can vary.");
            }
            DeviceSettings::ReflectaInfrared(settings) => {
                ui.label(format!(
                    "Strip focus {} · Exposure {}%",
                    settings.focus, settings.relative_exposure_percent
                ));
                ui.small("The archive keeps native IR samples. Automatic repair checks alignment for this frame.");
            }
            DeviceSettings::ReflectaHighResolutionStrip(_) => {
                ui.label("High-resolution RGB strip scan");
                if let Some(position) = recipe.strip_focus {
                    ui.small(format!("Requested focus {position} · Relative units"));
                }
            }
            DeviceSettings::Reflecta(_) => {
                ui.label(format!("Strip focus {}", recipe.strip_focus.unwrap_or(1)));
                ui.small("Device position in relative units.");
            }
            DeviceSettings::Epson(settings) => {
                if let Ok(profile) = settings.profile() {
                    let origin = if recipe.carrier == Carrier::EpsonReflective {
                        "Flatbed"
                    } else {
                        "Holder"
                    };
                    ui.small(format!(
                        "{origin} origin in px\nX {}   Y {}",
                        profile.geometry.x, profile.geometry.y
                    ));
                }
            }
            DeviceSettings::EpsonOverview(_) => {
                ui.small("Dry film holder · full overview");
                ui.small("Dimensions describe the original holder scan.");
            }
        }
    }
    if let Some(area) = recipe.crop_um {
        ui.small(format!(
            "Output crop in mm\nX {:.3}   Y {:.3}\n{:.3} × {:.3}",
            area.x_um as f64 / 1000.,
            area.y_um as f64 / 1000.,
            area.width_um as f64 / 1000.,
            area.height_um as f64 / 1000.
        ));
    }
    ui.small(format!(
        "Firmware {}\nDriver {}",
        recipe.firmware, recipe.driver_version
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::settings::Preferences;

    #[test]
    fn high_resolution_strips_accept_only_verified_rgb_focus_choices() {
        assert_eq!(strip_focus_5000(None, Some(1)), None);
        assert_eq!(strip_focus_5000(Some([1, 7]), Some(1)), None);
        assert_eq!(strip_focus_5000(Some([1, 8]), None), Some(1));
        for value in 0..=31 {
            let expected = if value == 8 { 8 } else { 1 };
            assert_eq!(strip_focus_5000(Some([1, 8]), Some(value)), Some(expected));
        }
        for infrared in [false, true] {
            for high in [false, true] {
                assert!(strip_resolution(1250, infrared, high));
                assert!(!strip_resolution(2500, infrared, high));
                assert_eq!(strip_resolution(5000, infrared, high), high && !infrared);
            }
        }
    }

    #[test]
    fn paper_and_holder_can_be_selected_in_a_narrow_panel() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut selected = Carrier::EpsonHolder;
        for (label, expected) in [
            ("Paper photo", Carrier::EpsonReflective),
            ("Film holder", Carrier::EpsonHolder),
        ] {
            let input = |events| egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(144.0, 400.0),
                )),
                events,
                ..Default::default()
            };
            let output = ctx.run_ui(input(vec![]), |ui| {
                selected = epson_source_picker(ui, selected);
                if selected == Carrier::EpsonReflective {
                    paper_instructions(ui);
                }
            });
            let target = output.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            });
            let mat = output.shapes.iter().any(|s| {
                matches!(
                    &s.shape,
                    egui::Shape::Text(text) if text.galley.text().contains("white document mat")
                )
            });
            output.drop_without_applying_deltas();
            assert_eq!(mat, selected == Carrier::EpsonReflective);
            let pos = target.expect("source button text");
            let click = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let events = vec![egui::Event::PointerMoved(pos), click(true), click(false)];
            ctx.run_ui(input(events), |ui| {
                selected = epson_source_picker(ui, selected);
            })
            .drop_without_applying_deltas();
            assert_eq!(selected, expected);
        }
    }

    #[test]
    fn infrared_suspends_crop_and_focus_without_overwriting_folder_defaults() {
        let ctx = egui::Context::default();
        let mut tab = Workspace::new(&ctx, Preferences::default());
        tab.folder_settings.manual_focus = Some(12);
        tab.folder_settings.scan_area = Some(silvercraft::ScanArea {
            x_um: 500,
            y_um: 400,
            width_um: 35_000,
            height_um: 23_000,
        });
        tab.capture_infrared = true;
        assert!(tab.scan_options().infrared);
        assert!(tab.scan_options().area.is_none());
        assert_eq!(tab.capture_focus(), Some(1));
        assert_eq!(tab.scan_focus_label(), "Infrared · Focus 1");
        tab.capture_infrared = false;
        assert!(!tab.scan_options().infrared);
        assert_eq!(tab.scan_options().area.unwrap().width_um, 35_000);
        assert_eq!(tab.scan_focus_label(), "Manual focus 12");
    }

    #[test]
    fn changing_source_clears_live_preview_and_geometry_but_keeps_saved_frames_and_folder() {
        let ctx = egui::Context::default();
        let mut tab = Workspace::new(&ctx, Preferences::default());
        tab.folder = Some("synthetic-folder".into());
        tab.folder_settings.filename_prefix = "Test".into();
        tab.folder_settings.next_number = 45;
        tab.folder_settings.resolution_ppi = Some(2400);
        tab.folder_settings.scan_area = Some(silvercraft::ScanArea {
            x_um: 500,
            y_um: 400,
            width_um: 35_000,
            height_um: 23_000,
        });
        tab.source = FrameSource::Preview;
        tab.frame_carrier = Some(Carrier::EpsonHolder);
        tab.source_changed(Carrier::EpsonReflective);
        assert!(matches!(tab.source, FrameSource::Empty));
        assert!(tab.frame_carrier.is_none());
        assert!(tab.folder_settings.resolution_ppi.is_none());
        assert!(tab.folder_settings.scan_area.is_none());
        assert_eq!(
            tab.folder.as_deref(),
            Some(std::path::Path::new("synthetic-folder"))
        );
        assert_eq!(tab.folder_settings.filename_prefix, "Test");
        assert_eq!(tab.folder_settings.next_number, 45);

        tab.source = FrameSource::File("synthetic-paper.tiff".into());
        tab.frame_carrier = Some(Carrier::EpsonReflective);
        tab.invert_preview = false;
        tab.source_changed(Carrier::EpsonHolder);
        assert_eq!(tab.frame_carrier, Some(Carrier::EpsonReflective));
        assert_eq!(tab.display_label(), "Reflective");
        assert!(tab.selected_path().is_some());
    }
}
