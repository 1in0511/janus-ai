use eframe::egui::{self, Color32, Context, Frame, Stroke, epaint::Shadow};
mod palette;
pub(crate) use palette::palette;

pub(crate) const FONT_SIZE: f32 = 15.;
pub(crate) const CODE_FONT_SIZE: f32 = FONT_SIZE - 2.;
pub(crate) const TRACE_FONT_SIZE: f32 = FONT_SIZE - 2.;
/// Whole points, like every other size here. This was FONT_SIZE - 2.5, which made
/// trace bodies the one place that asked for a half-pixel glyph height under the
/// default font size; egui has no hinting to snap it back.
pub(crate) const TRACE_BODY_FONT_SIZE: f32 = FONT_SIZE - 3.;
pub(crate) const TOOLTIP_FONT_SIZE: f32 = FONT_SIZE - 2.;
pub(crate) const MENU_FONT_SIZE: f32 = FONT_SIZE - 1.;
pub(crate) const MESSAGE_LINE_HEIGHT: f32 = FONT_SIZE * 1.65;
pub(crate) const STRONG_FONT_FAMILY: &str = "system-strong";

pub(crate) fn floating_frame(context: &Context) -> Frame {
    Frame::NONE
        .fill(palette(context).main)
        .corner_radius(12)
        .stroke(Stroke::new(
            context.pixels_per_point().recip(),
            if palette(context).customized {
                palette(context).border
            } else {
                Color32::from_gray(235)
            },
        ))
        .shadow(Shadow {
            offset: [0, 4],
            blur: 20,
            spread: 0,
            color: Color32::from_black_alpha(14),
        })
}

pub(crate) const MAIN_FILL: Color32 = Color32::WHITE;
pub(crate) const SIDEBAR_FILL: Color32 = Color32::from_gray(249);
pub(crate) const INPUT_FILL: Color32 = Color32::from_gray(245);
pub(crate) const BUTTON_CORNER_RADIUS: u8 = 6;
pub(crate) const CONTROL_HOVER_FILL: Color32 = Color32::from_black_alpha(4);
pub(crate) const CONTROL_PRESSED_FILL: Color32 = Color32::from_black_alpha(7);
pub(crate) const CONTENT_WIDTH: f32 = 768.;
#[cfg(test)]
pub const TABLE_HEADER_FILL: Color32 = Color32::from_gray(249);
pub(crate) const CONTENT_LINE: Color32 = Color32::from_gray(232);
#[cfg(test)]
pub const TABLE_LINE: Color32 = CONTENT_LINE;
pub(crate) const TOOL_CHIPS_WIDTH: f32 = 320.;
pub(crate) const SIDEBAR_WIDTH: f32 = 192.;
pub(crate) const SETTINGS_WIDTH: f32 = 600.;
pub(crate) const ERROR_TEXT: Color32 = Color32::from_rgb(170, 55, 55);
pub(crate) const SUCCESS_TEXT: Color32 = Color32::from_rgb(35, 125, 80);
pub(crate) const DIFF_ADDED_TEXT: Color32 = Color32::from_rgb(28, 116, 63);
pub(crate) const DIFF_REMOVED_TEXT: Color32 = Color32::from_rgb(171, 49, 55);
pub(crate) const DIFF_ADDED_BACKGROUND: Color32 = Color32::from_rgb(231, 245, 234);
pub(crate) const DIFF_REMOVED_BACKGROUND: Color32 = Color32::from_rgb(253, 235, 236);

pub(crate) fn preferences(context: &Context) -> crate::domain::settings::Preferences {
    context
        .data(|data| data.get_temp(egui::Id::new("ui-preferences")))
        .unwrap_or(crate::domain::settings::Preferences {
            font_size: FONT_SIZE,
            code_font_size: CODE_FONT_SIZE,
            line_spacing: MESSAGE_LINE_HEIGHT / FONT_SIZE,
            ..Default::default()
        })
}

pub(crate) fn font_size(context: &Context) -> f32 {
    preferences(context).font_size
}
pub(crate) fn code_font_size(context: &Context) -> f32 {
    preferences(context).code_font_size
}
pub(crate) fn trace_font_size(context: &Context) -> f32 {
    TRACE_FONT_SIZE + font_size(context) - FONT_SIZE
}
pub(crate) fn trace_body_font_size(context: &Context) -> f32 {
    TRACE_BODY_FONT_SIZE + font_size(context) - FONT_SIZE
}
pub(crate) fn tooltip_font_size(context: &Context) -> f32 {
    TOOLTIP_FONT_SIZE + font_size(context) - FONT_SIZE
}
pub(crate) fn menu_font_size(context: &Context) -> f32 {
    MENU_FONT_SIZE + font_size(context) - FONT_SIZE
}

pub(crate) fn apply_preferences(
    context: &Context,
    mut preferences: crate::domain::settings::Preferences,
) {
    preferences.normalize();
    let previous = context.data(|data| {
        data.get_temp::<crate::domain::settings::Preferences>(egui::Id::new("ui-preferences"))
    });
    if previous == Some(preferences) {
        return;
    }
    context.data_mut(|data| data.insert_temp(egui::Id::new("ui-preferences"), preferences));
    context.style_mut(|style| {
        for (kind, font) in &mut style.text_styles {
            font.size = if *kind == egui::TextStyle::Monospace {
                preferences.code_font_size
            } else {
                preferences.font_size
            };
        }
    });
    context.request_repaint();
}

pub(crate) fn apply(context: &Context) {
    context.set_theme(egui::Theme::Light);
    let mut style = (*context.style()).clone();
    style.visuals = egui::Visuals::light();
    style.visuals.panel_fill = MAIN_FILL;
    style.visuals.window_fill = style.visuals.panel_fill;
    let floating = floating_frame(context);
    style.visuals.menu_corner_radius = floating.corner_radius;
    style.visuals.window_stroke = floating.stroke;
    style.visuals.popup_shadow = floating.shadow;
    style.spacing.menu_margin = egui::Margin::same(6);
    style.spacing.tooltip_width = 320.;
    style.interaction.tooltip_delay = 0.45;
    let hover_fill = CONTROL_HOVER_FILL;
    let pressed_fill = CONTROL_PRESSED_FILL;
    style.visuals.selection.bg_fill = pressed_fill;
    style.visuals.selection.stroke.color = style.visuals.text_color();
    style.visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    style.visuals.widgets.hovered.weak_bg_fill = hover_fill;
    style.visuals.widgets.active.weak_bg_fill = pressed_fill;
    style.visuals.widgets.open.weak_bg_fill = hover_fill;
    for visuals in [
        &mut style.visuals.widgets.inactive,
        &mut style.visuals.widgets.hovered,
        &mut style.visuals.widgets.active,
        &mut style.visuals.widgets.open,
    ] {
        visuals.bg_stroke = Stroke::NONE;
        visuals.corner_radius = egui::CornerRadius::same(BUTTON_CORNER_RADIUS);
        visuals.expansion = 0.;
    }
    style.spacing.item_spacing = egui::vec2(8., 8.);
    style.spacing.button_padding = egui::vec2(10., 8.);
    for font in style.text_styles.values_mut() {
        font.size = FONT_SIZE;
    }
    context.set_style(style);
}
