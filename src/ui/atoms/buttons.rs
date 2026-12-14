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

/// A button for removing something that cannot be got back: the first click turns it
/// into `confirm`, in red, and only a second click within a few seconds removes. Returns
/// whether that second click came. `id` tells apart the buttons of different things.
pub(crate) fn remove_button(
    ui: &mut egui::Ui,
    id: egui::Id,
    label: &str,
    confirm: &str,
    enabled: bool,
) -> bool {
    let now = ui.input(|input| input.time);
    let armed = ui
        .data(|data| data.get_temp::<f64>(id))
        .is_some_and(|at| now - at < 3.);
    let button = if armed {
        // Repaint so the button turns back once the few seconds are up.
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(250));
        egui::Button::new(egui::RichText::new(confirm).color(theme::palette(ui.ctx()).error_text()))
    } else {
        egui::Button::new(label)
    };
    if !ui.add_enabled(enabled, button).clicked() {
        return false;
    }
    if armed {
        ui.data_mut(|data| data.remove::<f64>(id));
    } else {
        ui.data_mut(|data| data.insert_temp(id, now));
    }
    armed
}
