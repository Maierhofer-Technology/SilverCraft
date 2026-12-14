//! TerraCraft's workbench surfaces and widget states with SilverCraft's orange accent.
use eframe::egui::{self, Color32, Stroke, Ui, vec2};

pub(super) struct Palette {
    pub canvas: Color32,
    pub surface: Color32,
    pub line: Color32,
    pub ink: Color32,
    pub muted: Color32,
    pub tint: Color32,
    pub accent: Color32,
    inactive: Color32,
    hovered: Color32,
    pub error: Color32,
}

pub(super) const LIGHT: Palette = Palette {
    canvas: Color32::from_rgb(244, 246, 248),
    surface: Color32::WHITE,
    line: Color32::from_rgb(216, 219, 224),
    ink: Color32::from_rgb(49, 54, 63),
    muted: Color32::from_rgb(90, 96, 106),
    tint: Color32::from_rgb(255, 240, 227),
    accent: Color32::from_rgb(151, 66, 18),
    inactive: Color32::from_rgb(235, 238, 241),
    hovered: Color32::from_rgb(225, 230, 235),
    error: Color32::from_rgb(170, 52, 48),
};

pub(super) const DARK: Palette = Palette {
    canvas: Color32::from_rgb(28, 31, 37),
    surface: Color32::from_rgb(37, 41, 49),
    line: Color32::from_rgb(69, 76, 90),
    ink: Color32::from_rgb(230, 233, 239),
    muted: Color32::from_rgb(182, 191, 206),
    tint: Color32::from_rgb(81, 53, 36),
    accent: Color32::from_rgb(255, 179, 120),
    inactive: Color32::from_rgb(46, 52, 62),
    hovered: Color32::from_rgb(56, 62, 74),
    error: Color32::from_rgb(255, 157, 151),
};

fn colors(dark: bool) -> &'static Palette {
    if dark { &DARK } else { &LIGHT }
}

pub(super) fn palette(ui: &Ui) -> &'static Palette {
    colors(ui.visuals().dark_mode)
}

pub(super) fn install(ctx: &egui::Context) {
    // Both styles stay ready when the OS changes appearance while a tab is open.
    ctx.all_styles_mut(|style| {
        let visuals = &mut style.visuals;
        let p = colors(visuals.dark_mode);
        visuals.panel_fill = p.canvas;
        visuals.window_fill = p.surface;
        visuals.window_stroke = Stroke::new(1.0, p.line);
        visuals.override_text_color = Some(p.ink);
        visuals.weak_text_color = Some(p.muted);
        visuals.selection.bg_fill = p.tint;
        visuals.selection.stroke = Stroke::new(1.0, p.accent);
        visuals.hyperlink_color = p.accent;
        visuals.warn_fg_color = p.accent;
        visuals.error_fg_color = p.error;
        visuals.code_bg_color = p.inactive;
        visuals.text_edit_bg_color = Some(p.canvas);
        let widgets = &mut visuals.widgets;
        for (state, fill) in [
            (&mut widgets.noninteractive, p.surface),
            (&mut widgets.inactive, p.inactive),
            (&mut widgets.hovered, p.hovered),
            (&mut widgets.active, p.tint),
            (&mut widgets.open, p.tint),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.fg_stroke = Stroke::new(1.0, p.ink);
            state.bg_stroke = Stroke::new(1.0, p.line);
            state.corner_radius = egui::CornerRadius::same(5);
        }
        widgets.hovered.bg_stroke = Stroke::new(1.0, p.accent);
        widgets.active.bg_stroke = Stroke::new(1.0, p.accent);
        style.spacing.item_spacing = vec2(6.0, 5.0);
        style.spacing.button_padding = vec2(9.0, 4.0);
        style.spacing.interact_size = vec2(28.0, 24.0);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(c: Color32) -> f32 {
        let [r, g, b, _] = egui::Rgba::from(c).to_array();
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    #[test]
    fn themes_keep_workbench_text_readable() {
        let ctx = egui::Context::default();
        install(&ctx);
        for (theme, p) in [(egui::Theme::Light, LIGHT), (egui::Theme::Dark, DARK)] {
            ctx.set_theme(theme);
            let style = ctx.global_style();
            assert_eq!(style.visuals.window_fill, p.surface);
            assert_eq!(style.visuals.text_color(), p.ink);
            for fg in [p.ink, p.muted, p.accent, p.error] {
                for bg in [p.surface, p.canvas, p.tint] {
                    let a = luminance(fg);
                    let b = luminance(bg);
                    let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                    assert!(ratio >= 4.5, "{fg:?} on {bg:?} has contrast {ratio}");
                }
            }
        }
    }
}
