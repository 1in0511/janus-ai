use crate::ui::theme;
use eframe::egui::{self, Align, Frame, Key, Layout, Margin, Modifiers, RichText, TextEdit};

pub(crate) struct MessageEdit {
    pub chat: u64,
    pub position: usize,
    pub content: String,
    pub focus: bool,
}

#[derive(PartialEq)]
pub(crate) enum EditAction {
    None,
    Cancel,
    Submit,
}

pub(crate) fn show(
    ui: &mut egui::Ui,
    edit: &mut MessageEdit,
    attachments: &[crate::domain::attachment::Attachment],
    command: bool,
    reply: bool,
) -> EditAction {
    let mut action = EditAction::None;
    Frame::NONE
        .fill(theme::palette(ui.ctx()).input)
        .corner_radius(16)
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            super::attachments::show(ui, attachments, false);
            let input = ui.add(
                TextEdit::multiline(&mut edit.content)
                    .id_salt(("message-edit", edit.chat, edit.position))
                    .desired_width(f32::INFINITY)
                    .desired_rows(3)
                    .frame(false),
            );
            if edit.focus {
                input.request_focus();
                edit.focus = false;
            }
            let shortcut = input.has_focus()
                && ui.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::Enter));
            ui.add_space(8.);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let colors = theme::palette(ui.ctx());
                // A reply is only changed; a message is sent again.
                let label = if reply {
                    t!("保存", "Save")
                } else {
                    t!("重新生成", "Regenerate")
                };
                let submit = egui::Button::new(RichText::new(label).color(colors.on_accent()))
                    .fill(colors.accent);
                let valid = !edit.content.trim().is_empty() || !attachments.is_empty() || command;
                if ui.add_enabled(valid, submit).clicked() || (valid && shortcut) {
                    action = EditAction::Submit;
                }
                if ui.button(t!("取消", "Cancel")).clicked() {
                    action = EditAction::Cancel;
                }
            });
        });
    action
}
