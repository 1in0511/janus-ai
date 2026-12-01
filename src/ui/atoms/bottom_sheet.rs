use crate::ui::theme;
use eframe::egui::{self, Align2, Color32, Id, Margin, Modal, Vec2};
use std::time::Duration;

#[derive(Default)]
pub(crate) struct BottomSheet {
    opened_at: Option<f64>,
    height: Option<f32>,
}

impl BottomSheet {
    pub(crate) fn prepare(&mut self, context: &egui::Context) {
        if self.opened_at.is_none() {
            self.opened_at = Some(context.input(|input| input.time));
            context.memory_mut(|memory| {
                if let Some(focused) = memory.focused() {
                    memory.surrender_focus(focused);
                }
                memory.close_popup();
            });
        }
    }

    pub(crate) fn show<R>(
        &mut self,
        context: &egui::Context,
        id: Id,
        contents: impl FnOnce(&mut egui::Ui, f32) -> R,
    ) -> R {
        self.prepare(context);
        let id = id.with(self.opened_at.unwrap().to_bits());
        let elapsed = context.input(|input| input.time) - self.opened_at.unwrap();
        let progress = (elapsed as f32 / 0.28).clamp(0., 1.);
        let openness = 1. - (1. - progress).powi(4);
        let screen = context.screen_rect();
        let width = (screen.width() - 32.).clamp(0., 600.);
        let max_height = (screen.height() - 32.).clamp(0., 560.);
        let frame = theme::floating_frame(context).inner_margin(Margin::same(20));
        let margins = frame.total_margin().sum();
        let offset = (self.height.unwrap_or(max_height) + 16.) * (1. - openness);
        let response = Modal::new(id)
            .area(
                Modal::default_area(id)
                    .anchor(Align2::CENTER_BOTTOM, Vec2::new(0., offset - 16.))
                    .constrain(false)
                    .fade_in(false)
                    .default_width(width),
            )
            .backdrop_color(Color32::from_black_alpha((20. * openness).round() as u8))
            .frame(frame)
            .show(context, |ui| {
                ui.set_width((width - margins.x).max(0.));
                contents(ui, (max_height - margins.y).max(0.))
            });
        self.height = Some(response.response.rect.height());
        if progress < 1. {
            context.request_repaint_after(Duration::from_millis(16));
        }
        response.inner
    }
}
