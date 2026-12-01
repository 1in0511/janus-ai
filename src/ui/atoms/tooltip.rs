use crate::ui::theme;
use eframe::egui::{self, Response, RichText};

pub(crate) trait TooltipExt {
    fn tooltip(self, text: impl AsRef<str>) -> Self;
}

impl TooltipExt for Response {
    fn tooltip(self, text: impl AsRef<str>) -> Self {
        let text = text.as_ref();
        if text.trim().is_empty()
            || (self.layer_id.order != egui::Order::Foreground
                && self.ctx.memory(|memory| memory.any_popup_open()))
        {
            return self;
        }
        self.on_hover_ui(|ui| {
            let max_width = ui
                .spacing()
                .tooltip_width
                .min((ui.ctx().screen_rect().width() - 32.).max(1.));
            ui.set_max_width(max_width);
            ui.add(
                egui::Label::new(
                    RichText::new(text)
                        .size(theme::tooltip_font_size(ui.ctx()))
                        .color(theme::palette(ui.ctx()).neutral(95)),
                )
                .wrap()
                .selectable(false),
            );
        })
    }
}

#[cfg(test)]
mod tests;
