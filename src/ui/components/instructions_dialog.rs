use crate::ui::theme;
use eframe::egui::{self, Id, Key, Margin, Modal, Modifiers, RichText, TextEdit};

pub(crate) enum Action {
    Save,
    KeepOpen,
    Close,
}

/// Edits what one chat asks of the model on top of the default instructions. Saving
/// empty text clears them. Modal, so the chat cannot change under it; Esc or Cancel
/// closes it, and clicking beside it does not, so the text is not lost to a stray click.
/// The field is the chat's own, so its undo history never holds another chat's text.
/// `others` are the instructions other chats have, newest first, offered to start from.
pub(crate) fn show(
    context: &egui::Context,
    chat: u64,
    text: &mut String,
    others: &[String],
) -> Action {
    let mut open = true;
    let mut save = false;
    Modal::new(Id::new("instructions-dialog"))
        .frame(theme::floating_frame(context).inner_margin(Margin::same(20)))
        .show(context, |ui| {
            let width = (context.screen_rect().width() - 120.).clamp(240., 460.);
            ui.set_width(width);
            ui.label(RichText::new(t!("对话指令", "Chat instructions")).strong());
            ui.add_space(6.);
            ui.label(
                RichText::new(t!(
                    "只用于这个对话：跟在默认指令之后，随每次请求发送。",
                    "For this chat only: sent with every request, after the default instructions."
                ))
                .weak(),
            );
            if !others.is_empty() {
                ui.add_space(4.);
                let labels: Vec<String> = others.iter().map(|other| preview(other)).collect();
                let picked = crate::ui::atoms::Dropdown::new(("instructions-from", chat))
                    .compact()
                    .width(120. ..=width)
                    .show(
                        ui,
                        &t!("用其他对话的指令", "Use another chat's"),
                        None,
                        |_| labels.iter().map(String::as_str).collect(),
                    )
                    .selected;
                if let Some(index) = picked {
                    text.clone_from(&others[index]);
                }
            }
            ui.add_space(6.);
            // Long instructions scroll inside the field so Save stays on screen.
            let height = (context.screen_rect().height() - 260.).clamp(120., 480.);
            let response = egui::ScrollArea::vertical()
                .id_salt(chat)
                .max_height(height)
                .show(ui, |ui| {
                    ui.add(
                        TextEdit::multiline(text)
                            .desired_width(width)
                            .desired_rows(8)
                            .hint_text(t!(
                                "例如：你是一位耐心的英语老师，用中文讲解，用英文举例。",
                                "E.g. You are a patient English teacher: explain simply and give two examples."
                            )),
                    )
                })
                .inner;
            if ui.memory(|memory| memory.focused().is_none()) {
                response.request_focus();
            }
            ui.add_space(6.);
            ui.horizontal(|ui| {
                save = ui.button(t!("保存", "Save")).clicked()
                    || ui.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::Enter));
                if ui
                    .add_enabled(!text.is_empty(), egui::Button::new(t!("清除", "Clear")))
                    .clicked()
                {
                    text.clear();
                }
                if ui.button(t!("取消", "Cancel")).clicked() {
                    open = false;
                }
            });
        });
    if save {
        Action::Save
    } else if open {
        Action::KeepOpen
    } else {
        Action::Close
    }
}

/// The start of `instructions`, on one line, to tell them apart in a list.
fn preview(instructions: &str) -> String {
    let line = instructions
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .trim();
    match line.char_indices().nth(40) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line.to_owned(),
    }
}
