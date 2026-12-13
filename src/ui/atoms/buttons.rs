use super::{Icon, TooltipExt, draw_icon};
use crate::ui::theme;
use eframe::egui::{self, Color32, Response, Vec2};

pub(crate) fn action_button(ui: &mut egui::Ui, icon: Icon, label: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(24.), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    let highlighted = response.hovered() || response.has_focus();
    if ui.is_enabled() && highlighted {
        ui.painter().rect_filled(
            rect,
            theme::palette(ui.ctx()).radius,
            ui.visuals().widgets.hovered.weak_bg_fill,
        );
    }
    super::icon::draw_icon_sized(
        ui,
        icon,
        rect.center(),
        if theme::palette(ui.ctx()).customized {
            if highlighted {
                theme::palette(ui.ctx()).text
            } else {
                theme::palette(ui.ctx()).muted
            }
        } else {
            Color32::from_gray(if highlighted { 100 } else { 155 })
        },
        15.,
    );
    response.tooltip(label)
}

pub(crate) fn circle_button(ui: &mut egui::Ui, icon: Icon, label: &str, size: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    let highlighted = ui.is_enabled() && (response.hovered() || response.has_focus());
    ui.painter().circle_filled(
        rect.center(),
        size / 2.,
        if highlighted {
            if response.is_pointer_button_down_on() {
                theme::palette(ui.ctx()).pressed
            } else {
                theme::palette(ui.ctx()).hover
            }
        } else {
            Color32::TRANSPARENT
        },
    );
    super::icon::draw_icon_sized(
        ui,
        icon,
        rect.center(),
        if theme::palette(ui.ctx()).customized {
            if highlighted {
                theme::palette(ui.ctx()).text
            } else {
                theme::palette(ui.ctx()).muted
            }
        } else {
            Color32::from_gray(if highlighted { 75 } else { 115 })
        },
        18.,
    );
    response.tooltip(label)
}

pub(crate) fn icon_button(
    ui: &mut egui::Ui,
    icon: Icon,
    label: &str,
    size: f32,
    active: bool,
) -> Response {
    let colors = theme::palette(ui.ctx());
    let foreground = if active {
        colors.on_accent()
    } else {
        ui.visuals().text_color()
    };
    let response = ui.add(
        egui::Button::new("")
            .min_size(Vec2::splat(size))
            .frame(false),
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    let pressed = ui.is_enabled() && response.is_pointer_button_down_on();
    let highlighted = ui.is_enabled() && (response.hovered() || response.has_focus());
    let fill = if active {
        colors.accent_fill(pressed, highlighted)
    } else if pressed {
        ui.visuals().widgets.active.weak_bg_fill
    } else if highlighted {
        ui.visuals().widgets.hovered.weak_bg_fill
    } else {
        Color32::TRANSPARENT
    };
    if active && (pressed || highlighted) {
        let highlight_fill = if pressed {
            ui.visuals().widgets.active.weak_bg_fill
        } else {
            ui.visuals().widgets.hovered.weak_bg_fill
        };
        ui.painter().rect_filled(
            response.rect,
            f32::from(theme::palette(ui.ctx()).radius),
            highlight_fill,
        );
    }
    let corner_radius = if active {
        size / 2.
    } else {
        f32::from(theme::palette(ui.ctx()).radius)
    };
    ui.painter().rect_filled(response.rect, corner_radius, fill);
    draw_icon(ui, icon, response.rect.center(), foreground);
    response.tooltip(label)
}

pub(crate) fn nav_button(ui: &mut egui::Ui, icon: Icon, label: &str, selected: bool) -> Response {
    let response = ui
        .scope(|ui| {
            theme::quiet_selection(ui);
            ui.add_sized(
                [ui.available_width(), 42.],
                egui::Button::new("")
                    .selected(selected)
                    .corner_radius(theme::palette(ui.ctx()).radius)
                    .stroke(egui::Stroke::NONE),
            )
        })
        .inner;
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    let color = ui.visuals().text_color();
    draw_icon(
        ui,
        icon,
        response.rect.left_center() + egui::vec2(26., 0.),
        color,
    );
    ui.painter().text(
        response.rect.left_center() + egui::vec2(44., 0.),
        egui::Align2::LEFT_CENTER,
        label,
        egui::TextStyle::Button.resolve(ui.style()),
        color,
    );
    response
}
