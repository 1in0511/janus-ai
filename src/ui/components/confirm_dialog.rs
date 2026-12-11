use crate::ui::theme;
use eframe::egui::{self, Id, Layout, Margin, Modal, RichText};

pub(crate) enum Action {
    Confirm,
    /// The way that loses nothing, where the dialog offers one.
    Alternative,
    KeepOpen,
    Close,
}

/// Ask before an action that cannot be undone. The dialog is modal: nothing behind it
/// takes input while it is open, and clicking the backdrop cancels it. `alternative`
/// names a way to get the same result without the loss; it comes first.
pub(crate) fn show(
    context: &egui::Context,
    title: &str,
    body: &str,
    confirm: &str,
    alternative: Option<&str>,
) -> Action {
    let mut action = Action::KeepOpen;
    let response = Modal::new(Id::new("confirm-dialog"))
        .frame(theme::floating_frame(context).inner_margin(Margin::same(20)))
        .show(context, |ui| {
            ui.set_max_width(if alternative.is_some() { 500. } else { 360. });
            ui.label(RichText::new(title).strong());
            ui.add_space(8.);
            ui.add(egui::Label::new(body).wrap());
            ui.add_space(16.);
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(alternative) = alternative {
                    if ui.button(RichText::new(alternative).strong()).clicked() {
                        action = Action::Alternative;
                    }
                }
                let danger = theme::palette(ui.ctx()).error_text();
                if ui.button(RichText::new(confirm).color(danger)).clicked() {
                    action = Action::Confirm;
                }
                if ui.button(t!("取消", "Cancel")).clicked() {
                    action = Action::Close;
                }
            });
        });
    if matches!(action, Action::KeepOpen) && response.should_close() {
        Action::Close
    } else {
        action
    }
}
