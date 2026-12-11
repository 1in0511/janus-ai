use eframe::egui::{self, Key, TextEdit, Vec2};

pub(crate) enum Action {
    Save,
    KeepOpen,
    Close,
}

pub(crate) fn show(context: &egui::Context, title: &mut String) -> Action {
    let mut open = true;
    let mut save = false;
    egui::Window::new(t!("重命名对话", "Rename chat"))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .open(&mut open)
        .show(context, |ui| {
            let response = ui.add(TextEdit::singleline(title).desired_width(300.));
            save = ui.button(t!("保存", "Save")).clicked()
                || (response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)));
        });

    if save && !title.trim().is_empty() {
        Action::Save
    } else if open {
        Action::KeepOpen
    } else {
        Action::Close
    }
}
