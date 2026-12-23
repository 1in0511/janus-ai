use crate::ui::theme;
use eframe::egui::{self, Frame, Margin, TextEdit};

pub(crate) fn text_input(ui: &mut egui::Ui, text: &mut String, hint: &str, password: bool) -> bool {
    text_field(ui, text, hint, password).changed()
}

/// The same, with all that happened to it.
pub(crate) fn text_field(
    ui: &mut egui::Ui,
    text: &mut String,
    hint: &str,
    password: bool,
) -> egui::Response {
    let fill = theme::palette(ui.ctx()).input;
    Frame::NONE
        .fill(fill)
        .corner_radius(8)
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.add(
                TextEdit::singleline(text)
                    .hint_text(hint)
                    .password(password)
                    .frame(false)
                    .desired_width(f32::INFINITY),
            )
        })
        .inner
}
