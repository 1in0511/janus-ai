use crate::ui::theme;
use eframe::egui::{self, Id, Key, Layout, Margin, Modal, RichText, TextEdit};

pub(crate) enum Action {
    Save,
    KeepOpen,
    Close,
}

/// Modal, so the chat cannot change under it; Esc or Cancel closes it, and clicking
/// beside it does not, so a title being typed is not lost to a stray click.
pub(crate) fn show(context: &egui::Context, title: &mut String) -> Action {
    let mut open = true;
    let mut save = false;
    Modal::new(Id::new("rename-dialog"))
        .frame(theme::floating_frame(context).inner_margin(Margin::same(20)))
        .show(context, |ui| {
            ui.label(RichText::new(t!("重命名对话", "Rename chat")).strong());
            ui.add_space(8.);
            let response = ui.add(TextEdit::singleline(title).desired_width(300.));
            if ui.memory(|memory| memory.focused().is_none()) {
                response.request_focus();
            }
            ui.add_space(12.);
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                save = ui.button(t!("保存", "Save")).clicked()
                    || (response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)));
                if ui.button(t!("取消", "Cancel")).clicked() {
                    open = false;
                }
            });
        });

    if save && !title.trim().is_empty() {
        Action::Save
    } else if open {
        Action::KeepOpen
    } else {
        Action::Close
    }
}
