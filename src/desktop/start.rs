use super::{Operation, SilverCraft, ribbon, theme::palette};
use eframe::egui::{self, Align2, FontId, Rect, RichText, Ui, pos2, vec2};
use ribbon::Icon;
use silvercraft::{ScannerCandidate, ScannerSelection, driver_packages::Driver};

impl SilverCraft {
    pub(super) fn start_page(&mut self, ui: &mut Ui) {
        let occupied = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != self.active)
            .flat_map(|(_, tab)| {
                tab.scanner
                    .iter()
                    .map(|s| s.location.clone())
                    .chain(tab.connecting.iter().cloned())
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
        ui.painter().rect_filled(rail, 0, palette(ui).surface);
        ui.painter().line_segment(
            [rail.right_top(), rail.right_bottom()],
            (1.0, palette(ui).line),
        );
        let pad = if compact { 10.0 } else { 18.0 };
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(rail.shrink2(vec2(pad, 24.0))),
            |ui| {
                ui.image((self.icon.id(), vec2(40.0, 40.0)));
                if !compact {
                    ui.add_space(8.0);
                    ui.label(RichText::new("SilverCraft").size(21.0).strong());
                }
                ui.add_space(if compact { 6.0 } else { 25.0 });
                let nav_width = ui.available_width();
                let (row, nav_response) =
                    ui.allocate_exact_size(vec2(nav_width, 36.0), egui::Sense::hover());
                ui.painter().rect_filled(row, 6, palette(ui).tint);
                ui.painter().rect_filled(
                    Rect::from_min_size(row.left_center() - vec2(0.0, 8.0), vec2(3.0, 16.0)),
                    2,
                    palette(ui).accent,
                );
                ribbon::paint_icon(
                    ui,
                    row.left_center() + vec2(20.0, 0.0),
                    19.0,
                    Icon::Scan,
                    palette(ui).ink,
                    palette(ui).accent,
                );
                nav_response.on_hover_text("Start");
                if !compact {
                    ui.painter().text(
                        row.left_center() + vec2(39.0, 0.0),
                        Align2::LEFT_CENTER,
                        "Start",
                        FontId::proportional(14.0),
                        palette(ui).ink,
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
                    if (tab.scanner.is_some()
                        || tab.folder.is_some()
                        || !matches!(tab.source, super::FrameSource::Empty))
                        && ui
                            .add_enabled(
                                tab.operation.is_none(),
                                egui::Button::new("Back to workspace"),
                            )
                            .clicked()
                    {
                        tab.picking_device = false;
                    }
                    ui.label(RichText::new("Choose a scanner").strong().size(if compact {
                        23.0
                    } else {
                        30.0
                    }));
                    ui.add_space(if compact { 12.0 } else { 22.0 });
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
                                self.settings.open_drivers(&mut self.packages, None);
                            }
                        });
                    });
                    ui.add_space(10.0);
                    if tab.operation.is_none() && !tab.status.is_empty() {
                        ui.colored_label(palette(ui).error, &tab.status);
                    } else if tab.candidates.is_empty() {
                        panel(ui).show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let (rect, _) =
                                    ui.allocate_exact_size(vec2(44.0, 44.0), egui::Sense::hover());
                                ui.painter().rect_filled(rect, 8, palette(ui).canvas);
                                ribbon::paint_icon(
                                    ui,
                                    rect.center(),
                                    25.0,
                                    Icon::Scan,
                                    palette(ui).ink,
                                    palette(ui).accent,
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
                                            .color(palette(ui).muted),
                                    );
                                });
                            });
                        });
                    }
                    let mut candidate = None;
                    for device in &tab.candidates {
                        let state = DeviceState::resolve(
                            device,
                            occupied.contains(&device.location),
                            tab.connecting.as_ref() == Some(&device.location),
                            |driver| {
                                self.packages
                                    .installed(driver)
                                    .map(|installed| driver.supports_capture(&installed.package))
                            },
                        );
                        if scanner_row(ui, device, state, tab.operation.is_none()).clicked()
                            && tab.operation.is_none()
                        {
                            match state {
                                DeviceState::Ready(driver) => {
                                    if let Some(worker) = self.packages.installed(driver) {
                                        candidate = Some((device.clone(), worker.clone()));
                                    }
                                }
                                DeviceState::Install(driver) | DeviceState::Update(driver) => {
                                    self.settings.open_drivers(&mut self.packages, Some(driver));
                                }
                                _ => {}
                            }
                        }
                        ui.add_space(8.0);
                    }
                    if let Some((candidate, worker)) = candidate {
                        tab.connecting = Some(candidate.location.clone());
                        tab.start_operation(
                            ui.ctx(),
                            "Identifying the selected scanner…",
                            move || {
                                ScannerSelection::connect_packaged(&candidate, worker)
                                    .map(Box::new)
                                    .map(Operation::Connected)
                            },
                        );
                    }
                });
        });
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DeviceState {
    Ready(Driver),
    Install(Driver),
    Update(Driver),
    Identifying,
    Occupied,
    Discovery,
}

impl DeviceState {
    fn resolve(
        device: &ScannerCandidate,
        occupied: bool,
        identifying: bool,
        supports_capture: impl FnOnce(Driver) -> Option<bool>,
    ) -> Self {
        if identifying {
            return Self::Identifying;
        }
        if occupied {
            return Self::Occupied;
        }
        let Some(driver) = Driver::ALL.into_iter().find(|driver| {
            device.capture_requires_identification && driver.usb_id() == device.usb_id
        }) else {
            return Self::Discovery;
        };
        match supports_capture(driver) {
            Some(true) => Self::Ready(driver),
            Some(false) => Self::Update(driver),
            None => Self::Install(driver),
        }
    }

    fn status(self) -> &'static str {
        match self {
            Self::Ready(_) => "Ready",
            Self::Install(_) => "Install driver…",
            Self::Update(_) => "Update driver…",
            Self::Identifying => "Identifying…",
            Self::Occupied => "Open in another tab",
            Self::Discovery => "Discovery only",
        }
    }
}

fn scanner_name(device: &ScannerCandidate) -> String {
    let name = device
        .product_name
        .as_deref()
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if name.is_empty()
        || name.eq_ignore_ascii_case("scanner")
        || name.eq_ignore_ascii_case("USB scanner")
    {
        device.family.to_owned()
    } else {
        name
    }
}

fn scanner_row(
    ui: &mut Ui,
    device: &ScannerCandidate,
    state: DeviceState,
    idle: bool,
) -> egui::Response {
    let p = palette(ui);
    let name = scanner_name(device);
    let address = format!("USB {}", device.location);
    let action = match state {
        DeviceState::Ready(_) => Some("Identify the scanner and open its workspace"),
        DeviceState::Install(_) => Some("Open the driver manager for this scanner"),
        DeviceState::Update(_) => Some("Choose a driver with capture support for this scanner"),
        _ => None,
    };
    let active = idle && action.is_some() && ui.is_enabled();
    let width = ui.available_width();
    let stacked = width < 440.0;
    let show_icon = width >= 286.0;
    let left = if show_icon { 57.0 } else { 12.0 };
    let right = if active { 34.0 } else { 12.0 };
    let content = (width - left - right).max(1.0);
    let accent = if active { p.accent } else { p.muted };
    let status = ui.painter().layout(
        state.status().to_owned(),
        FontId::proportional(13.0),
        accent,
        content,
    );
    let text_width = if stacked {
        content
    } else {
        content - status.size().x - 16.0
    };
    let title = ui
        .painter()
        .layout(name.clone(), FontId::proportional(16.0), p.ink, text_width);
    let detail = ui.painter().layout(
        address.clone(),
        FontId::monospace(12.0),
        p.muted,
        text_width,
    );
    let text_height = title.size().y + 3.0 + detail.size().y;
    let height = text_height + if stacked { status.size().y + 5.0 } else { 0.0 };
    let (_, rect) = ui.allocate_space(vec2(width, height + 24.0));
    let id = ui.make_persistent_id(("usb-scanner", &device.usb_id, &device.location));
    let sense = if active {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let response = ui.interact(rect, id, sense);
    let highlighted = active && (response.hovered() || response.has_focus());
    ui.painter().rect(
        rect,
        8,
        if highlighted { p.tint } else { p.surface },
        (
            if response.has_focus() { 2.0 } else { 1.0 },
            if highlighted { p.accent } else { p.line },
        ),
        egui::StrokeKind::Inside,
    );
    if show_icon {
        ribbon::paint_icon(
            ui,
            rect.left_center() + vec2(29.0, 0.0),
            26.0,
            Icon::Scan,
            p.ink,
            accent,
        );
    }
    let origin = rect.min + vec2(left, 12.0);
    let detail_pos = origin + vec2(0.0, title.size().y + 3.0);
    let status_pos = if stacked {
        origin + vec2(0.0, text_height + 5.0)
    } else {
        rect.right_center() - vec2(right + status.size().x, status.size().y * 0.5)
    };
    ui.painter().galley(origin, title, p.ink);
    ui.painter().galley(detail_pos, detail, p.muted);
    ui.painter().galley(status_pos, status, accent);
    if active {
        let center = rect.right_center() - vec2(17.0, 0.0);
        ui.painter().line(
            vec![
                center - vec2(3.0, 5.0),
                center + vec2(2.0, 0.0),
                center + vec2(-3.0, 5.0),
            ],
            (1.7, accent),
        );
    }
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            active,
            format!("{name}, {address}, {}", state.status()),
        )
    });
    if active {
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(action.unwrap_or_default())
    } else {
        response
    }
}

fn panel(ui: &Ui) -> egui::Frame {
    egui::Frame::NONE
        .fill(palette(ui).surface)
        .stroke((1.0, palette(ui).line))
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
        palette(ui).tint
    } else {
        palette(ui).surface
    };
    let border = if enabled && (active || primary) {
        palette(ui).accent
    } else {
        palette(ui).line
    };
    ui.painter().rect(
        rect,
        8,
        fill,
        (if response.has_focus() { 2.5 } else { 1.0 }, border),
        egui::StrokeKind::Inside,
    );
    let center = rect.min + vec2(30.0, if wide { 33.0 } else { 25.0 });
    ribbon::paint_icon(ui, center, 26.0, icon, palette(ui).ink, palette(ui).accent);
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
        palette(ui).ink,
    );
    let galley = ui.painter().layout(
        detail.to_owned(),
        FontId::proportional(12.5),
        palette(ui).muted,
        rect.right() - origin.x - 12.0,
    );
    ui.painter()
        .galley(origin + vec2(0.0, 23.0), galley, palette(ui).muted);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), title)
    });
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use silvercraft::driver_packages::Package;

    fn synthetic(driver: Driver) -> ScannerCandidate {
        ScannerCandidate {
            family: "Test scanner family",
            usb_id: driver.usb_id().to_owned(),
            product_name: Some("  Synthetic   high-resolution film scanner  ".into()),
            location: "test-bus:12".into(),
            capture_available: false,
            capture_requires_identification: true,
        }
    }

    #[test]
    fn devices_require_their_own_capture_package_before_identification() {
        for driver in Driver::ALL {
            let mut device = synthetic(driver);
            assert_eq!(
                scanner_name(&device),
                "Synthetic high-resolution film scanner"
            );
            device.product_name = Some(" USB Scanner ".into());
            assert_eq!(scanner_name(&device), device.family);
            let resolve = |version: Option<&str>| {
                DeviceState::resolve(&device, false, false, |requested| {
                    assert_eq!(requested, driver);
                    version.map(|v| {
                        requested.supports_capture(&Package {
                            version: v.to_owned(),
                            size: 12,
                            sha256: "ab".repeat(32),
                        })
                    })
                })
            };
            assert_eq!(resolve(None), DeviceState::Install(driver));
            assert_eq!(resolve(Some("0.2.0")), DeviceState::Ready(driver));
            if driver == Driver::EpsonV850 {
                assert_eq!(resolve(Some("0.1.1")), DeviceState::Update(driver));
            }
            assert_eq!(
                DeviceState::resolve(&device, true, false, |_| unreachable!()),
                DeviceState::Occupied
            );
            assert_eq!(
                DeviceState::resolve(&device, false, true, |_| unreachable!()),
                DeviceState::Identifying
            );
            device.usb_id = "0000:0000".into();
            assert_eq!(
                DeviceState::resolve(&device, false, false, |_| unreachable!()),
                DeviceState::Discovery
            );
        }
    }

    fn draw_row(
        ctx: &egui::Context,
        state: DeviceState,
        width: f32,
        idle: bool,
        events: Vec<egui::Event>,
    ) -> egui::Response {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 300.0))),
            events,
            ..Default::default()
        };
        let device = synthetic(Driver::EpsonV850);
        let mut response = None;
        let output = ctx.run_ui(input, |ui| {
            response = Some(scanner_row(ui, &device, state, idle));
        });
        let response = response.unwrap();
        let labels = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(text) => Some(Rect::from_min_size(text.pos, text.galley.size())),
                _ => None,
            })
            .collect::<Vec<_>>();
        output.drop_without_applying_deltas();
        assert!(response.rect.width() <= width + 1.0);
        assert!(labels.len() >= 3, "Missing scanner name, address or status");
        assert!(
            labels
                .iter()
                .take(3)
                .all(|label| response.rect.expand(1.0).contains_rect(*label))
        );
        response
    }

    #[test]
    fn one_row_handles_pointer_and_keyboard_at_narrow_and_wide_widths() {
        let ready = DeviceState::Ready(Driver::EpsonV850);
        for width in [190.0, 298.0, 560.0] {
            let ctx = egui::Context::default();
            let row = draw_row(&ctx, ready, width, true, vec![]);
            let pos = row.rect.left_center() + vec2(8.0, 0.0);
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let moved = draw_row(
                &ctx,
                ready,
                width,
                true,
                vec![egui::Event::PointerMoved(pos)],
            );
            assert!(moved.hovered());
            let click = draw_row(&ctx, ready, width, true, vec![button(true), button(false)]);
            assert!(click.clicked());
            click.request_focus();
            let enter = egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            };
            assert!(draw_row(&ctx, ready, width, true, vec![enter]).clicked());
            for state in [
                DeviceState::Install(Driver::EpsonV850),
                DeviceState::Update(Driver::EpsonV850),
            ] {
                assert!(
                    draw_row(&ctx, state, width, true, vec![])
                        .sense
                        .senses_click()
                );
            }
            for state in [
                DeviceState::Occupied,
                DeviceState::Identifying,
                DeviceState::Discovery,
            ] {
                assert!(
                    !draw_row(&ctx, state, width, true, vec![])
                        .sense
                        .senses_click()
                );
            }
            assert!(
                !draw_row(&ctx, ready, width, false, vec![])
                    .sense
                    .senses_click()
            );
        }
    }
}
