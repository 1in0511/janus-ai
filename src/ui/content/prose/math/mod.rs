mod cache;
mod copy;
mod inline;

use crate::ui::atoms::{self, Icon, MenuItem, TooltipExt};
use eframe::egui::{self, Color32, Rect};
pub(super) use inline::{InlineFormula, append, paint};
use std::sync::Arc;

pub(super) struct Formula {
    uri: String,
    svg: Arc<[u8]>,
    // Dimensions in em, independent of UI font size, zoom and theme.
    size: egui::Vec2,
}

impl Formula {
    fn size(&self, font: f32, width: f32) -> egui::Vec2 {
        let size = self.size * font;
        size * (width.max(1.) / size.x.max(1.)).min(1.)
    }

    fn paint(&self, ui: &egui::Ui, rect: Rect, color: Color32) {
        // A page of formulas laid out at once, as a chat opened at its end is, would
        // otherwise draw each into a picture, out of view or not.
        if !ui.is_rect_visible(rect) {
            return;
        }
        // Its picture is let go when out of view for a while, like any other.
        crate::ui::pictures::drawn(ui.ctx(), &self.uri);
        egui::Image::from_bytes(self.uri.clone(), self.svg.clone())
            .tint(color)
            .paint_at(ui, rect);
    }
}

fn source_menu(ui: &mut egui::Ui, rect: Rect, source: &str, id: egui::Id) {
    let response = ui.interact(rect, id, egui::Sense::click()).tooltip(source);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Image, ui.is_enabled(), source)
    });
    if atoms::context_menu(
        ui,
        &response,
        &[MenuItem::new(t!("复制公式", "Copy formula"), Icon::Copy)],
    ) == Some(0)
    {
        ui.ctx().copy_text(source.to_owned());
    }
}

pub(super) fn display(ui: &mut egui::Ui, source: &str, style: super::inline::InlineStyle<'_>) {
    match cache::get(ui.ctx(), source, true) {
        Ok(formula) => {
            let size = formula.size(super::inline::font_size(ui), ui.available_width());
            let (rect, _) =
                ui.allocate_exact_size(size + egui::vec2(0., 12.), egui::Sense::hover());
            formula.paint(
                ui,
                Rect::from_center_size(rect.center(), size),
                ui.visuals().text_color(),
            );
            source_menu(ui, rect, source, ui.id().with("display-formula"));
            if let Some(stream) = style.stream {
                stream.block_tail(rect);
            }
        }
        Err(_) => super::inline::label(
            ui,
            source,
            super::inline::InlineStyle {
                code: true,
                ..style
            },
        ),
    }
}
