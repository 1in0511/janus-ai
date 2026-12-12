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
    /// Put back the files the reply at `position` changed.
    Undo {
        chat: u64,
        position: usize,
        /// The files that go back, by path.
        files: Vec<String>,
    },
}

impl JanusApp {
    /// A dialog is open over the window, so the rest of it takes no input.
    pub(super) fn dialog_open(&self) -> bool {
        self.rename.is_some() || self.chat_instructions.is_some() || self.confirm.is_some()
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

    pub(super) fn request_undo(&mut self, chat: u64, position: usize) {
        let Some(found) = self.state.chats.iter().find(|found| found.id == chat) else {
            return;
        };
        if self.active.contains_key(&chat) || !found.can_undo(position) {
            return;
        }
        let mut files: Vec<String> = found
            .file_changes(position)
            .into_iter()
            .map(|change| change.path)
            .collect();
        files.sort();
        files.dedup();
        self.confirm = Some(Pending::Undo {
            chat,
            position,
            files,
        });
    }

    /// Puts back the files the reply at `position` changed, skipping any changed since.
    fn undo_changes(&mut self, chat: u64, position: usize) {
        if self.active.contains_key(&chat) {
            return;
        }
        let Some(index) = self.state.chats.iter().position(|found| found.id == chat) else {
            return;
        };
        let workspace = match crate::workspace::Workspace::restore(
            self.state.chats[index].workspace.as_deref(),
        ) {
            Ok(Some(workspace)) => workspace,
            Ok(None) => return,
            Err(error) => {
                self.show_toast(error, true);
                return;
            }
        };
        let changes = self.state.chats[index].file_changes(position);
        match workspace.undo(&changes) {
            Ok(undone) => {
                let mut restored: Vec<&str> = undone
                    .changes
                    .iter()
                    .map(|change| change.path.as_str())
                    .collect();
                restored.sort_unstable();
                restored.dedup();
                let message = if undone.skipped.is_empty() {
                    tf!("已还原 {} 个文件", "Restored {} files", restored.len())
                } else {
                    tf!(
                        "已还原 {} 个文件；{} 个之后又被修改过或无法还原，已保留原样",
                        "Restored {} files; {} were changed since or could not be restored and were left as they are",
                        restored.len(),
                        undone.skipped.len()
                    )
                };
                let failed = restored.is_empty();
                self.state.chats[index].record_undo(position, undone.changes, undone.skipped);
                self.dirty = true;
                self.show_toast(message, failed);
            }
            Err(error) => self.show_toast(error, true),
        }
    }

    pub(super) fn confirm_window(&mut self, context: &egui::Context) {
        let Some(pending) = self.confirm.take() else {
            return;
        };
        let alternative = matches!(pending, Pending::Restart { .. })
            .then_some(t!("在新对话中继续", "Continue in a new chat"));
        let (title, body, confirm) = match &pending {
            Pending::DeleteChat(id) => {
                let Some(chat) = self.state.chats.iter().find(|chat| chat.id == *id) else {
                    return;
                };
                (
                    t!("删除对话？", "Delete chat?").to_owned(),
                    tf!(
                        "“{}”的全部消息和工具记录都会被永久删除，无法恢复。",
                        "All messages and tool records in “{}” will be permanently deleted. This can't be undone.",
                        chat.title
                    ),
                    t!("删除", "Delete"),
                )
            }
            Pending::Restart { later, edited, .. } => (
                if *edited {
                    t!("提交修改并重新生成？", "Submit the edit and regenerate?").to_owned()
                } else {
                    t!("重新生成这条回复？", "Regenerate this reply?").to_owned()
                },
                tf!(
                    "这会永久删除此后的 {later} 轮对话及其工具记录，无法恢复。也可以在新对话中继续，这里保持原样。",
                    "This will permanently delete the {later} later turns and their tool records. This can't be undone. You can also continue in a new chat and keep this one as it is."
                ),
                t!("删除后续并继续", "Delete later turns and continue"),
            ),
            Pending::Undo { files, .. } => (
                t!(
                    "撤销这条回复的文件改动？",
                    "Undo this reply's file changes?"
                )
                .to_owned(),
                undo_body(files),
                t!("撤销改动", "Undo changes"),
            ),
        };
        match confirm_dialog::show(context, &title, &body, confirm, alternative) {
            confirm_dialog::Action::Confirm => self.confirmed(pending),
            confirm_dialog::Action::Alternative => self.in_new_chat(pending),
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
            Pending::Undo { chat, position, .. } => self.undo_changes(chat, position),
        }
    }

    /// Does what `pending` asked in a copy of the chat, leaving the original whole.
    fn in_new_chat(&mut self, pending: Pending) {
        if let Pending::Restart {
            chat,
            position,
            content,
            ..
        } = pending
        {
            // Restarting runs in whatever chat is selected, so only once the copy is.
            if self.state.selected == Some(chat)
                && self.request_ready()
                && self.branch_chat(chat, position)
            {
                self.editing = None;
                self.restart_message(position, &content);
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

/// What undoing changes: how many files, and which, the first few by name.
pub(super) fn undo_body(files: &[String]) -> String {
    const NAMED: usize = 6;
    let count = files.len();
    let mut body = tf!(
        "它改动过的 {count} 个文件会恢复到改动前的内容；之后又被修改过的文件会保留原样。",
        "The {count} files it changed go back to what they held before. Files changed since are left as they are."
    );
    body.push('\n');
    for file in files.iter().take(NAMED) {
        body.push_str("\n• ");
        body.push_str(file);
    }
    if count > NAMED {
        body.push('\n');
        body.push_str(&tf!("……以及另外 {} 个", "… and {} more", count - NAMED));
    }
    body
}
