use eframe::egui::{self, Id};

pub(crate) fn appearance(ui: &egui::Ui, id: Id, live: bool, duration: f64, delay: f64) -> f32 {
    let now = ui.input(|input| input.time);
    let born = ui.data_mut(|data| {
        *data.get_temp_mut_or_insert_with(id.with("appeared"), || {
            if live { now + delay } else { now - duration }
        })
    });
    let progress = ((now - born) / duration).clamp(0., 1.) as f32;
    if progress < 1. {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(16));
    }
    progress
}
