use crate::ui::theme;
use eframe::egui::{self, Id, Key, Layout, Margin, Modal, RichText, TextEdit};

pub(crate) enum Action {
    Save,
    KeepOpen,
    Close,
}

/// Modal, so the chat cannot change under it; Esc or Cancel closes it, and clicking
/// beside it does not, so a title being typed is not lost to a stray click.
/// The field is the chat's own, so its undo history never holds another chat's title.
pub(crate) fn show(context: &egui::Context, chat: u64, title: &mut String) -> Action {
    let mut open = true;
    let mut save = false;
    Modal::new(Id::new("rename-dialog"))
        .frame(theme::floating_frame(context).inner_margin(Margin::same(20)))
        .show(context, |ui| {
            ui.label(RichText::new(t!("重命名对话", "Rename chat")).strong());
            ui.add_space(8.);
            let response = ui
                .push_id(chat, |ui| {
                    ui.add(TextEdit::singleline(title).desired_width(300.))
                })
                .inner;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_in_one_chat_s_title_never_brings_back_another_s() {
        let context = egui::Context::default();
        let frame = |mut title: Option<(u64, &mut String)>, events: Vec<egui::Event>| {
            let _ = context.run(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |context| {
                    if let Some((chat, title)) = title.as_mut() {
                        show(context, *chat, title);
                    }
                },
            );
        };
        let mut first = "Alpha".to_owned();
        frame(Some((1, &mut first)), vec![]);
        frame(Some((1, &mut first)), vec![]);
        frame(
            Some((1, &mut first)),
            vec![egui::Event::Text(" one".into())],
        );
        assert_ne!(first, "Alpha");
        frame(None, vec![]);
        let mut second = "Beta".to_owned();
        frame(Some((2, &mut second)), vec![]);
        frame(Some((2, &mut second)), vec![]);
        let undo = egui::Event::Key {
            key: Key::Z,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        };
        frame(Some((2, &mut second)), vec![undo]);
        assert_eq!(second, "Beta");
    }
}
