use super::theme::palette;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, RichText, Stroke, Ui, pos2, vec2,
};

pub(super) const CHROME: Color32 = Color32::from_rgb(29, 32, 38);
pub(super) const CHROME_TEXT: Color32 = Color32::from_rgb(226, 230, 237);
pub(super) const ORANGE: Color32 = Color32::from_rgb(255, 174, 112);
pub(super) const ACTION_WIDTH: f32 = 76.0;
const ACTION_HEIGHT: f32 = 64.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Capture,
    PositionFocus,
    Inspect,
    Repair,
    Export,
}

impl Mode {
    const ALL: [Self; 5] = [
        Self::PositionFocus,
        Self::Capture,
        Self::Inspect,
        Self::Repair,
        Self::Export,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Capture => "Capture",
            Self::PositionFocus => "Position & focus",
            Self::Inspect => "Inspect",
            Self::Repair => "Dust & scratches",
            Self::Export => "Export",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Capture => Icon::Scan,
            Self::PositionFocus => Icon::Focus,
            Self::Inspect => Icon::Inspect,
            Self::Repair => Icon::Repair,
            Self::Export => Icon::Save,
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Capture => "Save scans to the project folder.",
            Self::PositionFocus => "Align the film, set focus, and make a preview.",
            Self::Inspect => "Review frames and measure relative density.",
            Self::Repair => "Retouch by hand or use an infrared mask.",
            Self::Export => "Save the full-precision archival TIFF.",
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Icon {
    Open,
    Save,
    Scan,
    Refresh,
    Previous,
    Next,
    NudgeBack,
    NudgeForward,
    Focus,
    Inspect,
    Repair,
    Fit,
    Actual,
    Proof,
    Settings,
}

pub(super) fn floating_frame(ui: &Ui) -> egui::Frame {
    egui::Frame::NONE
        .fill(palette(ui).surface)
        .stroke(Stroke::new(1.0, palette(ui).line))
        .corner_radius(8)
        .inner_margin(8)
        .shadow(egui::epaint::Shadow {
            offset: [0, 3],
            blur: 15,
            spread: 0,
            color: Color32::from_black_alpha(if ui.visuals().dark_mode { 64 } else { 25 }),
        })
}

pub(super) fn group(ui: &mut Ui, label: &str, width: f32, contents: impl FnOnce(&mut Ui)) {
    ui.allocate_ui_with_layout(
        vec2(width, ACTION_HEIGHT + 17.0),
        egui::Layout::top_down(egui::Align::Center),
        |ui| {
            ui.set_width(width);
            ui.horizontal_top(contents);
            ui.label(RichText::new(label).size(11.0).color(palette(ui).muted));
        },
    );
}

pub(super) fn switcher(ui: &mut Ui, mode: Mode, height: f32) -> Option<Mode> {
    let response = ui.add_sized(vec2(100.0, height), egui::Button::new("").frame(false));
    let rect = response.rect;
    let painter = ui.painter();
    painter.rect(
        rect,
        8,
        palette(ui).surface,
        Stroke::new(1.0, palette(ui).line),
        egui::StrokeKind::Inside,
    );
    if response.hovered() || response.has_focus() {
        painter.rect_filled(rect.shrink(5.0), 5, palette(ui).tint);
    }
    painter.line_segment(
        [
            rect.left_top() + vec2(8.0, 2.0),
            rect.right_top() + vec2(-8.0, 2.0),
        ],
        Stroke::new(3.0, ORANGE),
    );
    let center = rect.center();
    paint_icon(
        ui,
        center + vec2(0.0, -19.0),
        27.0,
        mode.icon(),
        palette(ui).ink,
        ORANGE,
    );
    painter.text(
        center + vec2(0.0, 4.0),
        Align2::CENTER_CENTER,
        mode.label(),
        FontId::proportional(11.5),
        palette(ui).ink,
    );
    painter.text(
        center + vec2(-4.0, 23.0),
        Align2::CENTER_CENTER,
        "Workspace",
        FontId::proportional(9.0),
        palette(ui).muted,
    );
    let caret = center + vec2(28.0, 23.0);
    painter.line(
        vec![
            caret + vec2(-3.0, -1.0),
            caret + vec2(0.0, 2.0),
            caret + vec2(3.0, -1.0),
        ],
        Stroke::new(1.0, palette(ui).muted),
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            true,
            format!("Workspace: {}", mode.label()),
        )
    });

    workspace_menu(&response, mode)
}

/// Keep the preview accessible in a short window, including at 200% UI scale.
pub(super) fn compact_bar(
    ui: &mut Ui,
    mode: Mode,
    width: f32,
    actions: impl FnOnce(&mut Ui),
) -> Option<Mode> {
    floating_frame(ui)
        .inner_margin(4)
        .show(ui, |ui| {
            ui.set_width(width - 10.0);
            ui.horizontal(|ui| {
                let selector = ui.button(format!("Workspace  ·  {}  ▾", mode.label()));
                let picked = workspace_menu(&selector, mode);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let tools = ui.button("Tools  ▾");
                    egui::Popup::from_toggle_button_response(&tools)
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        .layout(egui::Layout::top_down(egui::Align::Min))
                        .show(|ui| {
                            ui.set_width((width - 24.0).min(920.0));
                            egui::ScrollArea::horizontal()
                                .id_salt(("workspace-tools-menu", mode.label()))
                                .show(ui, |ui| {
                                    ui.horizontal_top(actions);
                                });
                        });
                });
                picked
            })
            .inner
        })
        .inner
}

fn workspace_menu(response: &egui::Response, mode: Mode) -> Option<Mode> {
    egui::Popup::menu(response)
        .width(310.0)
        .show(|ui| {
            let compact = ui.ctx().content_rect().height() < 440.0;
            if !compact {
                ui.small("WORKSPACE");
            }
            let mut chosen = None;
            for item in Mode::ALL {
                let response = ui.add_sized(
                    vec2(310.0, if compact { 29.0 } else { 43.0 }),
                    egui::Button::selectable(item == mode, "").frame(false),
                );
                let row = response.rect;
                if item == mode || response.hovered() || response.has_focus() {
                    ui.painter().rect_filled(row, 5, palette(ui).tint);
                }
                if item == mode {
                    ui.painter().rect_filled(
                        Rect::from_min_size(
                            row.min + vec2(2.0, 4.0),
                            vec2(3.0, row.height() - 8.0),
                        ),
                        2,
                        palette(ui).accent,
                    );
                }
                if response.has_focus() {
                    ui.painter().rect_stroke(
                        row,
                        5,
                        (1.5, palette(ui).accent),
                        egui::StrokeKind::Inside,
                    );
                }
                paint_icon(
                    ui,
                    pos2(row.left() + 21.0, row.center().y),
                    22.0,
                    item.icon(),
                    palette(ui).ink,
                    palette(ui).accent,
                );
                ui.painter().text(
                    row.min + vec2(41.0, 7.0),
                    Align2::LEFT_TOP,
                    item.label(),
                    FontId::proportional(13.0),
                    palette(ui).ink,
                );
                if !compact {
                    ui.painter().text(
                        row.min + vec2(41.0, 24.0),
                        Align2::LEFT_TOP,
                        item.description(),
                        FontId::proportional(11.0),
                        palette(ui).muted,
                    );
                }
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::Button,
                        true,
                        item == mode,
                        item.label(),
                    )
                });
                if response.clicked() {
                    chosen = Some(item);
                    ui.close();
                }
            }
            chosen
        })
        .and_then(|popup| popup.inner)
}

pub(super) fn action(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    enabled: bool,
    selected: bool,
) -> egui::Response {
    draw_button(ui, icon, label, enabled, selected, false)
}

pub(super) fn icon_button(ui: &mut Ui, icon: Icon, label: &str, selected: bool) -> egui::Response {
    draw_button(ui, icon, label, true, selected, true)
}

fn draw_button(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    enabled: bool,
    selected: bool,
    compact: bool,
) -> egui::Response {
    let size = if compact {
        vec2(28.0, 28.0)
    } else {
        vec2(ACTION_WIDTH, ACTION_HEIGHT)
    };
    let response = ui
        .add_enabled_ui(enabled, |ui| {
            ui.add_sized(size, egui::Button::selectable(selected, "").frame(false))
        })
        .inner;
    let enabled = response.enabled();
    let rect = response.rect;
    let text = if enabled {
        ui.visuals().text_color()
    } else {
        ui.visuals().weak_text_color().gamma_multiply(0.75)
    };
    if enabled && (selected || response.hovered() || response.has_focus()) {
        let fill = if selected {
            palette(ui).tint
        } else {
            ui.visuals().widgets.hovered.weak_bg_fill
        };
        ui.painter().rect_filled(rect.shrink(1.0), 5, fill);
    }
    if enabled && selected {
        ui.painter().line_segment(
            [
                rect.left_bottom() + vec2(8.0, -1.0),
                rect.right_bottom() + vec2(-8.0, -1.0),
            ],
            Stroke::new(2.0, palette(ui).accent),
        );
    }
    let center = if compact {
        rect.center()
    } else {
        pos2(rect.center().x, rect.top() + 21.0)
    };
    paint_icon(
        ui,
        center,
        if compact { 16.0 } else { 23.0 },
        icon,
        text,
        if enabled { palette(ui).accent } else { text },
    );
    if !compact {
        ui.painter().text(
            pos2(rect.center().x, rect.top() + 46.0),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(11.5),
            text,
        );
    }
    if response.has_focus() {
        ui.painter()
            .rect_stroke(rect, 5, (1.5, palette(ui).accent), egui::StrokeKind::Inside);
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, selected, label)
    });
    response.on_hover_text(label)
}

pub(super) fn paint_icon(
    ui: &Ui,
    center: Pos2,
    size: f32,
    icon: Icon,
    ink: Color32,
    accent: Color32,
) {
    let painter = ui.painter();
    let s = size / 24.0;
    let p = |x, y| center + vec2(x, y) * s;
    let stroke = Stroke::new((1.6 * s).max(1.0), ink);
    let glow = Stroke::new((1.8 * s).max(1.0), accent);
    let path = |points: &[(f32, f32)], pen| {
        painter.line(points.iter().map(|&(x, y)| p(x, y)).collect(), pen);
    };
    let box_stroke = |left, top, right, bottom, pen| {
        painter.rect_stroke(
            Rect::from_min_max(p(left, top), p(right, bottom)),
            CornerRadius::same(2),
            pen,
            egui::StrokeKind::Inside,
        );
    };
    match icon {
        Icon::Open => {
            path(
                &[
                    (-10., 7.),
                    (-10., -7.),
                    (-3., -7.),
                    (-1., -4.),
                    (9., -4.),
                    (9., -1.),
                ],
                stroke,
            );
            path(
                &[(-10., 7.), (-6., -1.), (11., -1.), (7., 7.), (-10., 7.)],
                glow,
            );
        }
        Icon::Save => {
            path(
                &[
                    (-8., -9.),
                    (5., -9.),
                    (9., -5.),
                    (9., 9.),
                    (-8., 9.),
                    (-8., -9.),
                ],
                stroke,
            );
            box_stroke(-5., 1., 6., 9., stroke);
            path(&[(-4., -8.), (-4., -3.), (4., -3.), (4., -8.)], glow);
        }
        Icon::Scan => {
            box_stroke(-10., -7., 10., 8., stroke);
            box_stroke(-5., -4., 5., 5., stroke);
            for x in [-7.5, 7.5] {
                for y in [-3.5, 1.0, 5.5] {
                    painter.circle_filled(p(x, y), 1.0 * s, accent);
                }
            }
        }
        Icon::Refresh => {
            let points = (0..=18)
                .map(|i| {
                    let angle = -0.5 + (i as f32 / 18.0) * 5.0;
                    (7.5 * angle.cos(), 7.5 * angle.sin())
                })
                .collect::<Vec<_>>();
            path(&points, stroke);
            path(&[(6., -8.), (7., -4.), (10., -5.)], glow);
        }
        Icon::Previous | Icon::Next | Icon::NudgeBack | Icon::NudgeForward => {
            let left = matches!(icon, Icon::Previous | Icon::NudgeBack);
            let sign = if left { -1.0 } else { 1.0 };
            path(&[(-8. * sign, 0.), (7. * sign, 0.)], stroke);
            path(&[(1. * sign, -5.), (7. * sign, 0.), (1. * sign, 5.)], glow);
            if matches!(icon, Icon::Previous | Icon::Next) {
                path(&[(10. * sign, -7.), (10. * sign, 7.)], stroke);
            }
        }
        Icon::Focus => {
            painter.circle_stroke(center, 5.5 * s, stroke);
            painter.circle_filled(center, 1.3 * s, accent);
            for (x, y) in [(-1., 0.), (1., 0.), (0., -1.), (0., 1.)] {
                path(&[(x * 6., y * 6.), (x * 10., y * 10.)], glow);
            }
        }
        Icon::Inspect => {
            painter.circle_stroke(p(-2., -2.), 6.0 * s, stroke);
            path(&[(2.5, 2.5), (9., 9.)], stroke);
            path(&[(-5., -2.), (1., -2.)], glow);
        }
        Icon::Repair => {
            path(
                &[(-5., 3.), (5., -8.), (9., -4.), (-1., 6.), (-5., 3.)],
                stroke,
            );
            path(
                &[(-5., 3.), (-8., 4.), (-10., 9.), (-4., 9.), (-1., 6.)],
                glow,
            );
            path(&[(-7., -9.), (-7., -3.)], glow);
            path(&[(-10., -6.), (-4., -6.)], glow);
        }
        Icon::Fit => {
            for (x, y) in [(-1., -1.), (-1., 1.), (1., -1.), (1., 1.)] {
                path(
                    &[(4. * x, 9. * y), (9. * x, 9. * y), (9. * x, 4. * y)],
                    stroke,
                );
            }
            box_stroke(-3., -3., 3., 3., glow);
        }
        Icon::Actual => {
            box_stroke(-9., -8., 9., 8., stroke);
            path(&[(-3., -2.), (0., -5.), (0., 5.)], glow);
        }
        Icon::Proof => {
            painter.circle_stroke(center, 8.0 * s, stroke);
            painter.add(egui::Shape::convex_polygon(
                (0..=12)
                    .map(|i| {
                        let a =
                            std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 12.0;
                        p(a.cos() * 7., a.sin() * 7.)
                    })
                    .collect(),
                accent,
                Stroke::NONE,
            ));
        }
        Icon::Settings => {
            painter.circle_stroke(center, 3.2 * s, stroke);
            let points = (0..=32)
                .map(|i| {
                    let a = i as f32 * std::f32::consts::TAU / 32.0;
                    let r = if matches!(i % 4, 1 | 2) { 9.5 } else { 7.3 };
                    (a.cos() * r, a.sin() * r)
                })
                .collect::<Vec<_>>();
            path(&points, stroke);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_ribbon_fits_one_row_at_twice_the_normal_scale() {
        let ctx = egui::Context::default();
        super::super::theme::install(&ctx);
        for mode in Mode::ALL {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(390.0, 265.0))),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                let bar = ui.scope(|ui| compact_bar(ui, mode, 374.0, |_| unreachable!()));
                assert!(bar.inner.is_none());
                assert!(bar.response.rect.height() <= 40.0);
                assert!(bar.response.rect.width() <= 374.0);
            })
            .drop_without_applying_deltas();
        }
    }
}
