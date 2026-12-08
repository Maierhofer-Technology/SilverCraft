use super::{Operation, SilverCraft, ribbon};
use eframe::egui::{self, Align2, Color32, FontId, Rect, RichText, Ui, pos2, vec2};
use ribbon::Icon;
use silvercraft::{ScannerSelection, driver_packages::Driver};

const ACCENT: Color32 = Color32::from_rgb(157, 73, 24);

impl SilverCraft {
    pub(super) fn start_page(&mut self, ui: &mut Ui) {
        let occupied = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != self.active)
            .filter_map(|(_, tab)| {
                tab.scanner
                    .as_ref()
                    .map(|s| s.location.clone())
                    .or_else(|| tab.connecting.clone())
            })
            .collect::<Vec<_>>();
        let tab = &mut self.tabs[self.active];
        let full = ui.available_rect_before_wrap();
        let compact = full.width() < 690.0;
        let width = if compact {
            60.0
        } else {
            (full.width() * 0.19).min(212.0)
        };
        let rail = Rect::from_min_size(full.min, vec2(width, full.height()));
        ui.painter()
            .rect_filled(rail, 0, Color32::from_rgb(248, 249, 250));
        ui.painter()
            .line_segment([rail.right_top(), rail.right_bottom()], (1.0, ribbon::LINE));
        let pad = if compact { 10.0 } else { 18.0 };
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(rail.shrink2(vec2(pad, 24.0))),
            |ui| {
                ui.image((self.icon.id(), vec2(40.0, 40.0)));
                if !compact {
                    ui.add_space(8.0);
                    ui.label(RichText::new("SilverCraft").size(21.0).strong());
                }
                ui.add_space(25.0);
                let nav_width = ui.available_width();
                let (row, nav_response) =
                    ui.allocate_exact_size(vec2(nav_width, 36.0), egui::Sense::hover());
                ui.painter().rect_filled(row, 6, ribbon::TINT);
                ui.painter().rect_filled(
                    Rect::from_min_size(row.left_center() - vec2(0.0, 8.0), vec2(3.0, 16.0)),
                    2,
                    ACCENT,
                );
                ribbon::paint_icon(
                    ui,
                    row.left_center() + vec2(20.0, 0.0),
                    19.0,
                    Icon::Scan,
                    ribbon::INK,
                    ACCENT,
                );
                nav_response.on_hover_text("Start");
                if !compact {
                    ui.painter().text(
                        row.left_center() + vec2(39.0, 0.0),
                        Align2::LEFT_CENTER,
                        "Start",
                        FontId::proportional(14.0),
                        ribbon::INK,
                    );
                }
                ui.add_space(6.0);
                let settings = if compact {
                    ribbon::icon_button(ui, Icon::Settings, "Settings", false)
                } else {
                    ui.add_sized(
                        [nav_width, 32.0],
                        egui::Button::new("Settings").frame(false),
                    )
                };
                if settings.clicked() {
                    self.settings.open();
                }
            },
        );
        let margin = if compact { 16.0 } else { 32.0 };
        let body = Rect::from_min_max(
            pos2(rail.right() + margin, full.top() + margin),
            full.max - vec2(margin, 12.0),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
            egui::ScrollArea::vertical()
                .id_salt("scanner-picker")
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(RichText::new("Choose a scanner").strong().size(30.0));
                    ui.add_space(22.0);
                    let wide = ui.available_width() >= 510.0;
                    let width = if wide {
                        (ui.available_width() - 24.0) / 3.0
                    } else {
                        ui.available_width()
                    };
                    let layout = if wide {
                        egui::Layout::left_to_right(egui::Align::Min)
                    } else {
                        egui::Layout::top_down(egui::Align::Min)
                    };
                    ui.with_layout(layout, |ui| {
                        ui.spacing_mut().item_spacing = vec2(12.0, 6.0);
                        if ui
                            .add_enabled_ui(tab.operation.is_none(), |ui| {
                                tile(
                                    ui,
                                    width,
                                    wide,
                                    Icon::Refresh,
                                    "Refresh USB",
                                    "Find connected scanners",
                                    true,
                                )
                            })
                            .inner
                            .clicked()
                        {
                            tab.refresh_scanners(ui.ctx());
                        }
                        if tile(
                            ui,
                            width,
                            wide,
                            Icon::Open,
                            "Open Folder",
                            "Choose a scan folder",
                            false,
                        )
                        .clicked()
                        {
                            tab.choose_project(ui.ctx());
                        }
                        if tile(
                            ui,
                            width,
                            wide,
                            Icon::Inspect,
                            "Open TIFFs",
                            "Inspect saved frames",
                            false,
                        )
                        .clicked()
                        {
                            tab.open_dialog(ui.ctx());
                        }
                    });
                    ui.add_space(if wide { 30.0 } else { 18.0 });
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("USB scanners").strong().size(19.0));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Scanner drivers…").clicked() {
                                self.packages.open_drivers(ui.ctx());
                            }
                        });
                    });
                    ui.add_space(10.0);
                    if tab.candidates.is_empty() {
                        panel().show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let (rect, _) =
                                    ui.allocate_exact_size(vec2(44.0, 44.0), egui::Sense::hover());
                                ui.painter().rect_filled(rect, 8, ribbon::CANVAS);
                                ribbon::paint_icon(
                                    ui,
                                    rect.center(),
                                    25.0,
                                    Icon::Scan,
                                    ribbon::INK,
                                    ACCENT,
                                );
                                ui.add_space(5.0);
                                ui.vertical(|ui| {
                                    ui.strong(if tab.operation.is_some() {
                                        "Checking scanner status…"
                                    } else if tab.inventory_loaded {
                                        "No compatible scanner found"
                                    } else {
                                        "Ready for discovery"
                                    });
                                    ui.label(
                                        RichText::new("Connect a scanner and select Refresh USB.")
                                            .color(ribbon::MUTED),
                                    );
                                });
                            });
                        });
                    }
                    let candidate = tab.candidates.iter().find_map(|device| {
                        let in_use = occupied.contains(&device.location);
                        let epson = device.usb_id == Driver::EpsonV850.usb_id();
                        let status = if in_use {
                            "Open in another tab"
                        } else if epson {
                            "Connect Epson"
                        } else if !device.capture_requires_identification {
                            "Discovery only"
                        } else if self.packages.installed(Driver::ReflectaRps10m).is_some() {
                            "Connect"
                        } else {
                            "Install driver…"
                        };
                        let selected = panel()
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.horizontal_wrapped(|ui| {
                                    ui.strong(device.family);
                                    ui.monospace(&device.location);
                                });
                                if let Some(name) = &device.product_name {
                                    ui.small(name);
                                }
                                ui.add_enabled(
                                    tab.operation.is_none()
                                        && !in_use
                                        && (device.capture_requires_identification || epson),
                                    egui::Button::new(status).min_size(vec2(90.0, 27.0)),
                                )
                                .clicked()
                            })
                            .inner;
                        ui.add_space(8.0);
                        selected.then(|| device.clone())
                    });
                    if let Some(candidate) = candidate {
                        if candidate.usb_id == Driver::EpsonV850.usb_id() {
                            tab.connecting = Some(candidate.location.clone());
                            tab.start_operation(
                                ui.ctx(),
                                "Identifying the Epson film scanner…",
                                move || {
                                    ScannerSelection::connect(&candidate).map(Operation::Connected)
                                },
                            );
                        } else if let Some(worker) =
                            self.packages.installed(Driver::ReflectaRps10m).cloned()
                        {
                            tab.connecting = Some(candidate.location.clone());
                            tab.start_operation(
                                ui.ctx(),
                                "Identifying the selected scanner…",
                                move || {
                                    ScannerSelection::connect_packaged(&candidate, worker)
                                        .map(Operation::Connected)
                                },
                            );
                        } else {
                            self.packages.open_driver(ui.ctx(), Driver::ReflectaRps10m);
                        }
                    }
                });
        });
    }
}

fn panel() -> egui::Frame {
    egui::Frame::NONE
        .fill(Color32::WHITE)
        .stroke((1.0, ribbon::LINE))
        .corner_radius(8)
        .inner_margin(16)
}

fn tile(
    ui: &mut Ui,
    width: f32,
    wide: bool,
    icon: Icon,
    title: &str,
    detail: &str,
    primary: bool,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        vec2(width, if wide { 126.0 } else { 50.0 }),
        egui::Sense::click(),
    );
    let active = response.hovered() || response.has_focus();
    let enabled = ui.is_enabled();
    let fill = if enabled && (active || primary) {
        ribbon::TINT
    } else {
        Color32::WHITE
    };
    let border = if enabled && (active || primary) {
        ACCENT
    } else {
        ribbon::LINE
    };
    ui.painter().rect(
        rect,
        8,
        fill,
        (if response.has_focus() { 2.5 } else { 1.0 }, border),
        egui::StrokeKind::Inside,
    );
    let center = rect.min + vec2(30.0, if wide { 33.0 } else { 25.0 });
    ribbon::paint_icon(ui, center, 26.0, icon, ribbon::INK, ACCENT);
    let origin = rect.min
        + if wide {
            vec2(16.0, 65.0)
        } else {
            vec2(56.0, 5.0)
        };
    ui.painter().text(
        origin,
        Align2::LEFT_TOP,
        title,
        FontId::proportional(17.0),
        ribbon::INK,
    );
    let galley = ui.painter().layout(
        detail.to_owned(),
        FontId::proportional(12.5),
        ribbon::MUTED,
        rect.right() - origin.x - 12.0,
    );
    ui.painter()
        .galley(origin + vec2(0.0, 23.0), galley, ribbon::MUTED);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), title)
    });
    response
}
