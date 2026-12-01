use eframe::egui;

pub(crate) fn control_row<R>(
    ui: &mut egui::Ui,
    contents: impl FnOnce(&mut egui::Ui, f32) -> R,
) -> egui::InnerResponse<R> {
    let text_height = [
        egui::TextStyle::Body,
        egui::TextStyle::Button,
        ui.style().drag_value_text_style.clone(),
    ]
    .iter()
    .map(|style| ui.text_style_height(style))
    .fold(0., f32::max);
    let height = (text_height + ui.spacing().button_padding.y * 2.)
        .max(ui.spacing().interact_size.y)
        .max(32.);
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), height),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| contents(ui, height),
    )
}
