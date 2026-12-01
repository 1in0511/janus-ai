use eframe::egui;

pub(crate) fn centered(ui: &mut egui::Ui, width: f32, content: impl FnOnce(&mut egui::Ui)) {
    let width = ui.available_width().min(width);
    let padding = ((ui.available_width() - width) / 2.).max(0.);
    ui.horizontal(|ui| {
        ui.add_space(padding);
        ui.vertical(|ui| {
            ui.set_width(width);
            content(ui);
        });
    });
}
