use eframe::egui::{self, Id};

pub(crate) fn openness(ui: &egui::Ui, id: Id, expanded: bool) -> f32 {
    openness_with_duration(ui, id, expanded, 0.4)
}

pub(crate) fn openness_with_duration(ui: &egui::Ui, id: Id, expanded: bool, duration: f32) -> f32 {
    ui.ctx()
        .animate_bool_with_time_and_easing(id.with("openness"), expanded, duration, |time| {
            1. - (1. - time).powi(4)
        })
}

pub(crate) fn animated_body(
    ui: &mut egui::Ui,
    id: Id,
    openness: f32,
    expanded: bool,
    body: impl FnOnce(&mut egui::Ui),
) {
    if openness <= 0. {
        return;
    }
    let full_height = ui.data(|data| data.get_temp::<f32>(id.with("height")));
    let origin = ui.next_widget_position();
    let width = ui.available_width();
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(
        egui::Rect::from_min_size(origin, egui::vec2(width, ui.available_height())),
    ));
    if openness < 1. {
        let max_height = full_height.map(|height| height * openness).unwrap_or(10.);
        let mut clip = child.clip_rect();
        clip.max.y = clip.max.y.min(origin.y + max_height);
        child.set_clip_rect(clip);
    }
    child.multiply_opacity(openness);
    if !expanded {
        child.disable();
    }
    body(&mut child);
    let height = child.min_rect().height();
    ui.data_mut(|data| data.insert_temp(id.with("height"), height));
    ui.allocate_exact_size(egui::vec2(width, height * openness), egui::Sense::hover());
}
