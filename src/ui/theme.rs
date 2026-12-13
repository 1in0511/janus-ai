use crate::domain::settings::Appearance;
use eframe::egui::{self, Color32, Context, Frame, Stroke, epaint::Shadow};
pub(crate) mod palette;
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
    floating(palette(context), context.pixels_per_point())
}

fn floating(colors: palette::Palette, pixels_per_point: f32) -> Frame {
    Frame::NONE
        .fill(colors.main)
        .corner_radius(12)
        .stroke(Stroke::new(
            pixels_per_point.recip(),
            if colors.customized {
                colors.border
            } else {
                Color32::from_gray(235)
            },
        ))
        .shadow(Shadow {
            offset: [0, 4],
            blur: 20,
            spread: 0,
            color: Color32::from_black_alpha(if colors.customized { 60 } else { 14 }),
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
    context.set_theme(match preferences.appearance {
        Appearance::System => egui::ThemePreference::System,
        Appearance::Light => egui::ThemePreference::Light,
        Appearance::Dark => egui::ThemePreference::Dark,
    });
    context.all_styles_mut(|style| {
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

/// Makes buttons and rows marked selected in `ui` use the quiet pressed fill rather than
/// the text selection's colour.
pub(crate) fn quiet_selection(ui: &mut egui::Ui) {
    ui.visuals_mut().selection.bg_fill = palette(ui.ctx()).pressed;
}

/// Sets up the light and the dark style; which one shows follows
/// [`Appearance`], and the system's choice when it has not been set.
pub(crate) fn apply(context: &Context) {
    // Without a system answer (tests, some Linux desktops), fall back to light.
    context.options_mut(|options| options.fallback_theme = egui::Theme::Light);
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        let mut style = (*context.style_of(theme)).clone();
        configure(&mut style, theme, context.pixels_per_point());
        context.set_style_of(theme, style);
    }
}

fn configure(style: &mut egui::Style, theme: egui::Theme, pixels_per_point: f32) {
    let colors = palette::Palette::of(theme);
    style.visuals = match theme {
        egui::Theme::Light => egui::Visuals::light(),
        egui::Theme::Dark => egui::Visuals::dark(),
    };
    style.visuals.panel_fill = colors.main;
    style.visuals.window_fill = style.visuals.panel_fill;
    if colors.customized {
        // The same tones the light style takes from egui, drawn from this palette.
        style.visuals.extreme_bg_color = colors.main;
        style.visuals.faint_bg_color = colors.neutral(250);
        style.visuals.code_bg_color = colors.code_background();
        style.visuals.hyperlink_color = Color32::from_rgb(110, 180, 255);
        style.visuals.text_cursor.stroke.color = colors.text;
        let widgets = &mut style.visuals.widgets;
        widgets.noninteractive.bg_fill = colors.neutral(248);
        widgets.noninteractive.weak_bg_fill = colors.neutral(248);
        widgets.noninteractive.bg_stroke.color = colors.neutral(190);
        widgets.noninteractive.fg_stroke.color = colors.neutral(80);
        widgets.inactive.bg_fill = colors.neutral(230);
        widgets.inactive.fg_stroke.color = colors.neutral(60);
        widgets.hovered.bg_fill = colors.neutral(220);
        widgets.hovered.fg_stroke.color = colors.text;
        widgets.active.bg_fill = colors.neutral(165);
        widgets.active.fg_stroke.color = colors.text;
        widgets.open.bg_fill = colors.neutral(220);
        widgets.open.fg_stroke.color = colors.text;
    }
    let floating = floating(colors, pixels_per_point);
    style.visuals.menu_corner_radius = floating.corner_radius;
    style.visuals.window_stroke = floating.stroke;
    style.visuals.popup_shadow = floating.shadow;
    style.spacing.menu_margin = egui::Margin::same(6);
    style.spacing.tooltip_width = 320.;
    style.interaction.tooltip_delay = 0.45;
    let hover_fill = colors.hover;
    let pressed_fill = colors.pressed;
    // Selected text shows plainly; selected buttons and rows keep the quiet pressed fill
    // (`quiet_selection`). On white the pressed fill would leave selected text unmarked.
    style.visuals.selection.bg_fill = match theme {
        egui::Theme::Light => Color32::from_rgba_unmultiplied(0, 100, 255, 46),
        egui::Theme::Dark => pressed_fill,
    };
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
}
