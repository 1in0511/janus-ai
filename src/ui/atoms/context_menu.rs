use super::{Icon, icon::draw_icon_sized};
use crate::ui::theme;
use eframe::egui::{self, Response, Ui};

pub(crate) struct MenuItem<'a> {
    label: &'a str,
    icon: Icon,
    enabled: bool,
    destructive: bool,
    hint: Option<&'a str>,
}

impl<'a> MenuItem<'a> {
    pub(crate) fn new(label: &'a str, icon: Icon) -> Self {
        Self {
            label,
            icon,
            enabled: true,
            destructive: false,
            hint: None,
        }
    }

    /// Shown while the pointer rests on the item, such as the full path it stands for.
    pub(crate) fn hint(mut self, hint: &'a str) -> Self {
        self.hint = Some(hint);
        self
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
            ui.set_width(width(ui, items, 164.));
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

/// A menu that a click on `response` opens below it, `width` wide, and a second
/// click or a click elsewhere closes; the index of the item picked.
pub(crate) fn menu_below(
    ui: &Ui,
    response: &Response,
    items: &[MenuItem<'_>],
    width: f32,
) -> Option<usize> {
    let id = response.id.with("menu-below");
    if response.clicked() {
        ui.memory_mut(|memory| memory.toggle_popup(id));
    }
    let mut selected = None;
    egui::popup::popup_below_widget(
        ui,
        id,
        response,
        egui::popup::PopupCloseBehavior::CloseOnClickOutside,
        |ui| {
            ui.set_width(self::width(ui, items, width));
            ui.spacing_mut().item_spacing.y = 2.;
            for (index, item) in items.iter().enumerate() {
                if row(ui, item).clicked() {
                    selected = Some(index);
                }
            }
        },
    );
    if selected.is_some() {
        ui.memory_mut(|memory| memory.close_popup());
    }
    selected
}

/// How wide a menu is: `least`, or wider where a label would not fit at the menu font
/// size, up to a limit past which labels are cut short.
fn width(ui: &Ui, items: &[MenuItem<'_>], least: f32) -> f32 {
    let font = egui::FontId::proportional(theme::menu_font_size(ui.ctx()));
    let widest = ui.fonts(|fonts| {
        items
            .iter()
            .map(|item| {
                fonts
                    .layout_no_wrap(item.label.to_owned(), font.clone(), egui::Color32::WHITE)
                    .size()
                    .x
            })
            .fold(0., f32::max)
    });
    // The icon and the margins take 38 points beside the label.
    least.max(widest + 42.).min(least.max(360.))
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
        let mut label = egui::text::LayoutJob::simple_singleline(
            item.label.to_owned(),
            egui::FontId::proportional(theme::menu_font_size(ui.ctx())),
            color,
        );
        label.wrap = egui::text::TextWrapping::truncate_at_width(response.rect.width() - 38.);
        let label = ui.painter().layout_job(label);
        ui.painter().galley(
            response.rect.left_center() + egui::vec2(30., -label.size().y / 2.),
            label,
            color,
        );
        match item.hint {
            Some(hint) => response.on_hover_text(hint),
            None => response,
        }
    })
    .inner
}

#[cfg(test)]
mod tests;
