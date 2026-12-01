use eframe::egui::{self, Galley, Id, Rect};
use std::{cell::Cell, sync::Arc, time::Duration};

const RESOLVE_TIME: f64 = 0.18;

#[derive(Clone, Copy)]
pub(super) struct Stream<'a> {
    pub animate: bool,
    pub end: &'a Cell<Option<Rect>>,
    pub settles_at: &'a Cell<f64>,
}

impl Stream<'_> {
    pub(super) fn label(&self, ui: &mut egui::Ui, id: Id, galley: Arc<Galley>) -> egui::Response {
        let mut opacity = 1.;
        if self.animate {
            let now = ui.input(|input| input.time);
            let born = ui.data_mut(|data| {
                *data.get_temp_mut_or_insert_with(id.with("text-appeared"), || now)
            });
            let settles_at = born + RESOLVE_TIME;
            self.settles_at.set(self.settles_at.get().max(settles_at));
            opacity = ((now - born) / RESOLVE_TIME).clamp(0., 1.) as f32;
            if opacity < 1. {
                ui.ctx().request_repaint_after(Duration::from_millis(16));
            }
        }
        if opacity >= 1. {
            return ui.add(egui::Label::new(galley).selectable(true));
        }
        let layer = ui.layer_id();
        let start = ui
            .ctx()
            .graphics_mut(|graphics| graphics.entry(layer).next_idx());
        let response = ui.add(egui::Label::new(galley).selectable(true));
        // TextShape opacity is applied during tessellation. Painter opacity
        // would clone and recolor the cached galley, including old text.
        ui.ctx().graphics_mut(|graphics| {
            let list = graphics.entry(layer);
            for index in start.0..list.next_idx().0 {
                list.mutate_shape(egui::layers::ShapeIdx(index), |shape| {
                    if let egui::Shape::Text(text) = &mut shape.shape {
                        text.opacity_factor *= opacity;
                    }
                });
            }
        });
        response
    }

    pub(super) fn tail(&self, rect: Rect) {
        self.end.set(Some(Rect::from_center_size(
            rect.right_center() + egui::vec2(3., 0.),
            egui::vec2(2., 12.),
        )));
    }

    pub(super) fn block_tail(&self, rect: Rect) {
        self.end.set(Some(Rect::from_min_size(
            rect.left_bottom() + egui::vec2(1., 2.),
            egui::vec2(2., 12.),
        )));
    }
}

#[cfg(test)]
mod tests;
