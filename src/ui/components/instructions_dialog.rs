use eframe::egui::{self, Key, Modifiers, RichText, TextEdit, Vec2};

pub(crate) enum Action {
    Save,
    KeepOpen,
    Close,
}

/// Edits what one chat asks of the model on top of the default instructions. Saving
/// empty text clears them.
pub(crate) fn show(context: &egui::Context, text: &mut String) -> Action {
    let mut open = true;
    let mut save = false;
    egui::Window::new(t!("对话指令", "Chat instructions"))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .open(&mut open)
        .show(context, |ui| {
            let width = (context.screen_rect().width() - 120.).clamp(240., 460.);
            ui.set_width(width);
            ui.label(
                RichText::new(t!(
                    "只用于这个对话：跟在默认指令之后，随每次请求发送。",
                    "For this chat only: sent with every request, after the default instructions."
                ))
                .weak(),
            );
            ui.add_space(6.);
            // Long instructions scroll inside the field so Save stays on screen.
            let height = (context.screen_rect().height() - 260.).clamp(120., 480.);
            let response = egui::ScrollArea::vertical()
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
