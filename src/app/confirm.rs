use super::JanusApp;
use crate::{domain::Role, ui::components::confirm_dialog};
use eframe::egui;

/// An action that loses data, held until the user confirms it.
pub(super) enum Pending {
    DeleteChat(u64),
    /// Restart the selected chat from the user message at `position`, dropping the
    /// `later` exchanges that follow it.
    Restart {
        chat: u64,
        position: usize,
        content: String,
        later: usize,
        edited: bool,
    },
}

impl JanusApp {
    /// A dialog is open over the window, so the rest of it takes no input.
    pub(super) fn dialog_open(&self) -> bool {
        self.rename.is_some() || self.confirm.is_some()
    }

    pub(super) fn request_delete(&mut self, id: u64) {
        if self.state.chats.iter().any(|chat| chat.id == id) {
            self.confirm = Some(Pending::DeleteChat(id));
        }
    }

    /// Restart from the user message at `position`. Redoing the latest exchange runs at
    /// once, as it always has; restarting further back would delete every exchange after
    /// it, so the user confirms that first.
    pub(super) fn request_restart(&mut self, position: usize, content: String, edited: bool) {
        let Some(index) = self.current_index() else {
            return;
        };
        let chat = &self.state.chats[index];
        let later = chat
            .messages
            .iter()
            .skip(position + 1)
            .filter(|message| message.role == Role::User)
            .count();
        if later == 0 {
            self.restart_message(position, &content);
        } else {
            self.confirm = Some(Pending::Restart {
                chat: chat.id,
                position,
                content,
                later,
                edited,
            });
        }
    }

    pub(super) fn confirm_window(&mut self, context: &egui::Context) {
        let Some(pending) = self.confirm.take() else {
            return;
        };
        let (title, body, confirm) = match &pending {
            Pending::DeleteChat(id) => {
                let Some(chat) = self.state.chats.iter().find(|chat| chat.id == *id) else {
                    return;
                };
                (
                    "删除对话？".to_owned(),
                    format!(
                        "“{}”的全部消息和工具记录都会被永久删除，无法恢复。",
                        chat.title
                    ),
                    "删除",
                )
            }
            Pending::Restart { later, edited, .. } => (
                if *edited {
                    "提交修改并重新生成？".to_owned()
                } else {
                    "重新生成这条回复？".to_owned()
                },
                format!("这会永久删除此后的 {later} 轮对话及其工具记录，无法恢复。"),
                "删除后续并继续",
            ),
        };
        match confirm_dialog::show(context, &title, &body, confirm) {
            confirm_dialog::Action::Confirm => self.confirmed(pending),
            confirm_dialog::Action::KeepOpen => self.confirm = Some(pending),
            confirm_dialog::Action::Close => {}
        }
    }

    fn confirmed(&mut self, pending: Pending) {
        match pending {
            Pending::DeleteChat(id) => self.delete_chat(id),
            Pending::Restart {
                chat,
                position,
                content,
                ..
            } => {
                if self.state.selected == Some(chat) {
                    self.restart_message(position, &content);
                }
            }
        }
    }
}

#[cfg(test)]
impl JanusApp {
    pub(super) fn confirm_pending(&mut self) {
        if let Some(pending) = self.confirm.take() {
            self.confirmed(pending);
        }
    }
}
