use super::{Icon, icon::draw_icon_sized};
use crate::ui::theme;
use eframe::egui::{self, Response, Ui};

pub(crate) struct MenuItem<'a> {
    label: &'a str,
    icon: Icon,
    enabled: bool,
    destructive: bool,
}

impl<'a> MenuItem<'a> {
    pub(crate) fn new(label: &'a str, icon: Icon) -> Self {
        Self {
            label,
            icon,
            enabled: true,
            destructive: false,
        }
    }

    pub(crate) fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub(crate) fn destructive(mut self) -> Self {
        self.destructive = true;
        self
    }
}

pub(crate) fn context_menu(ui: &Ui, response: &Response, items: &[MenuItem<'_>]) -> Option<usize> {
    let id = response.id.with("context-menu");
    if items.is_empty() || !response.enabled() {
        if ui.memory(|memory| memory.is_popup_open(id)) {
            ui.memory_mut(|memory| memory.close_popup());
        }
        return None;
    }
    let position_id = id.with("position");
    if response.secondary_clicked() {
        if let Some(mut position) = ui.input(|input| input.pointer.interact_pos()) {
            if let Some(from_global) = ui.ctx().layer_transform_from_global(response.layer_id) {
                position = from_global * position;
            }
            ui.data_mut(|data| data.insert_temp(position_id, position));
            ui.memory_mut(|memory| memory.open_popup(id));
        }
    }
    if !ui.memory(|memory| memory.is_popup_open(id)) {
        return None;
    }
    let position = ui.data(|data| data.get_temp(position_id))?;
    let mut anchor = response.clone();
    anchor.rect = egui::Rect::from_min_size(position, egui::Vec2::ZERO);
    let mut selected = None;
    egui::popup::popup_below_widget(
        ui,
        id,
        &anchor,
        egui::popup::PopupCloseBehavior::CloseOnClickOutside,
        |ui| {
            ui.set_width(164.);
            ui.spacing_mut().item_spacing.y = 2.;
            for (index, item) in items.iter().enumerate() {
                if row(ui, item).clicked() {
                    selected = Some(index);
                }
            }
        },
    );
    if selected.is_some() || response.clicked() {
        ui.memory_mut(|memory| memory.close_popup());
    }
    selected
}

fn row(ui: &mut Ui, item: &MenuItem<'_>) -> Response {
    ui.add_enabled_ui(item.enabled, |ui| {
        let response = ui.add_sized(
            [ui.available_width(), 30.],
            egui::Button::new("").frame(false),
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), item.label)
        });
        let visuals = ui.style().interact(&response);
        if ui.is_enabled() && (response.hovered() || response.has_focus()) {
            ui.painter().rect_filled(
                response.rect,
                theme::palette(ui.ctx()).radius,
                visuals.weak_bg_fill,
            );
        }
        let color = if !ui.is_enabled() {
            theme::palette(ui.ctx()).neutral(175)
        } else if item.destructive {
            theme::palette(ui.ctx()).error_text()
        } else {
            theme::palette(ui.ctx()).neutral(75)
        };
        draw_icon_sized(
            ui,
            item.icon,
            response.rect.left_center() + egui::vec2(14., 0.),
            color,
            16.,
        );
        ui.painter().text(
            response.rect.left_center() + egui::vec2(30., 0.),
            egui::Align2::LEFT_CENTER,
            item.label,
            egui::FontId::proportional(theme::menu_font_size(ui.ctx())),
            color,
        );
        response
    })
    .inner
}

#[cfg(test)]
mod tests;
