use super::JanusApp;
use crate::{domain::Role, ui::components::confirm_dialog};
use eframe::egui;

/// An action that loses data, held until the user confirms it.
pub(super) enum Pending {
    DeleteChat(u64),
    /// Delete the chats picked together in the sidebar.
    DeleteChats(Vec<u64>),
    /// Restart the selected chat from the user message at `position`, dropping the
    /// `later` exchanges that follow it.
    Restart {
        chat: u64,
        position: usize,
        content: String,
        later: usize,
        edited: bool,
        /// The model to regenerate with, chosen once this is confirmed.
        model: Option<String>,
        /// The replies dropped whose file changes can still be undone, and the files.
        changed: Vec<usize>,
        files: Vec<String>,
        /// How many replies kept for the message an edit drops, the one shown included.
        dropped: usize,
    },
    /// Put back the files the reply at `position` changed.
    Undo {
        chat: u64,
        position: usize,
        /// The files that go back, by path.
        files: Vec<String>,
        /// What undoing leaves as it is.
        reach: crate::domain::UndoReach,
    },
    /// Close the window, stopping the replies being written or leaving changes that
    /// could not be saved, with the reason why.
    Quit {
        unsaved: Option<String>,
    },
    /// Replace every setting with those read from a file.
    ImportSettings(Box<crate::domain::Settings>),
}

impl Pending {
    /// The chat whose turns or files the dialog is about, where it is about one.
    fn chat(&self) -> Option<u64> {
        match self {
            Pending::Restart { chat, .. } | Pending::Undo { chat, .. } => Some(*chat),
            _ => None,
        }
    }
}

impl JanusApp {
    /// A dialog is open over the window, so the rest of it takes no input.
    pub(super) fn dialog_open(&self) -> bool {
        self.rename.is_some()
            || self.chat_instructions.is_some()
            || self.confirm.is_some()
            || self.attachment_preview.is_some()
            || self.sent_shown.is_some()
    }

    /// Whether a dialog open now asks about restarting or undoing in chat `id`.
    pub(super) fn confirm_holds(&self, id: u64) -> bool {
        self.confirm.as_ref().and_then(Pending::chat) == Some(id)
    }

    /// Closes the dialog without doing what it asked; a message that waited for the
    /// answer goes now.
    pub(super) fn dismiss_confirm(&mut self) {
        if let Some(chat) = self.confirm.take().as_ref().and_then(Pending::chat) {
            self.send_waiting(chat);
        }
    }

    /// Closing the window stops every reply being written, so while there are any it
    /// waits for the user to say so, as it does when the latest changes cannot be saved:
    /// they are saved now, while there is still a window to say they were not. Cmd+Q on
    /// macOS goes through the system menu and never asks; what was written is kept
    /// either way.
    pub(super) fn close_requested(&mut self, context: &egui::Context) {
        if self.quit_confirmed {
            return;
        }
        let unsaved = match self.store.is_some() {
            true => self.save_state().err(),
            // Nothing this session changed could be saved, and quitting loses it.
            false if self.unsaved_changes || self.dirty => Some(
                t!(
                    "历史记录读不出来，保存已暂停",
                    "saving is paused while the history cannot be read"
                )
                .into(),
            ),
            false => None,
        };
        if unsaved.is_none() && self.active.is_empty() {
            return;
        }
        context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        // A question already open is answered first; it is not dropped for this one.
        if self.confirm.is_none() {
            self.confirm = Some(Pending::Quit { unsaved });
        }
    }

    pub(super) fn request_delete(&mut self, id: u64) {
        if self.state.chats.iter().any(|chat| chat.id == id) {
            self.confirm = Some(Pending::DeleteChat(id));
        }
    }

    pub(super) fn request_delete_many(&mut self, mut ids: Vec<u64>) {
        ids.retain(|id| self.state.chats.iter().any(|chat| chat.id == *id));
        match ids.as_slice() {
            [] => {}
            [id] => self.request_delete(*id),
            _ => self.confirm = Some(Pending::DeleteChats(ids)),
        }
    }

    /// Restart from the user message at `position`. Redoing the latest exchange runs at
    /// once, as it always has; restarting further back would delete every exchange after
    /// it, so the user confirms that first. So does dropping a reply that changed files:
    /// its changes could no longer be undone, and the new reply would start from them;
    /// and editing a message whose earlier replies were kept, which drops them all.
    pub(super) fn request_restart(
        &mut self,
        position: usize,
        content: String,
        edited: bool,
        model: Option<String>,
    ) {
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
        let changed: Vec<usize> = (position + 1..chat.messages.len())
            .filter(|&reply| chat.messages[reply].role == Role::Assistant && chat.can_undo(reply))
            .collect();
        let mut files: Vec<String> = changed
            .iter()
            .flat_map(|&reply| chat.file_changes(reply))
            .map(|change| change.path)
            .collect();
        files.sort();
        files.dedup();
        let dropped = chat.replies_dropped(position, &content);
        if later == 0 && changed.is_empty() && dropped == 0 {
            // A message held to go after the reply being restarted waits for the new
            // one, as it does after the dialog.
            let chat = chat.id;
            let queued = self.send_after.contains(&chat);
            if let Some(model) = model {
                self.choose_model(model);
            }
            self.restart_message(position, &content);
            self.send_held(chat, queued);
        } else {
            self.confirm = Some(Pending::Restart {
                chat: chat.id,
                position,
                content,
                later,
                edited,
                model,
                changed,
                files,
                dropped,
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
        if self.workspace_busy(chat) {
            self.show_toast(workspace_busy(), true);
            return;
        }
        let reach = found.undo_reach(position);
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
            reach,
        });
    }

    /// Whether another chat is writing a reply in the workspace of `chat`: its changes
    /// interleave with the files undo would put back.
    fn workspace_busy(&self, chat: u64) -> bool {
        let workspace = |id: u64| {
            self.state
                .chats
                .iter()
                .find(|found| found.id == id)
                .and_then(|found| found.workspace.as_deref())
        };
        let Some(own) = workspace(chat) else {
            return false;
        };
        self.active
            .keys()
            .any(|&other| other != chat && workspace(other) == Some(own))
    }

    /// Puts back the files the reply at `position` changed, skipping any changed since.
    /// Returns whether it went ahead and put back every file not changed since: one
    /// that could not go back, as one an editor holds, keeps a reply to redo from
    /// being dropped with the record of its changes.
    fn undo_changes(&mut self, chat: u64, position: usize) -> bool {
        if self.active.contains_key(&chat) {
            return false;
        }
        if self.workspace_busy(chat) {
            self.show_toast(workspace_busy(), true);
            return false;
        }
        let Some(index) = self.state.chats.iter().position(|found| found.id == chat) else {
            return false;
        };
        // Undone meanwhile, as while a redo waited for its reply to stop: nothing is
        // left to put back.
        if !self.state.chats[index].can_undo(position) {
            return true;
        }
        let workspace = match crate::workspace::Workspace::restore(
            self.state.chats[index].workspace.as_deref(),
        ) {
            Ok(Some(workspace)) => workspace,
            Ok(None) => return false,
            Err(error) => {
                self.show_toast(error, true);
                return false;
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
                let (count, skipped) = (restored.len(), undone.skipped.len());
                let files = crate::i18n::count(count, "file", "files");
                let others = crate::i18n::count(skipped, "other file", "other files");
                let message = if skipped == 0 {
                    tf!("已还原 {count} 个文件", "Restored {files}")
                } else {
                    tf!(
                        "已还原 {count} 个文件；{skipped} 个之后又被修改过或无法还原，已保留原样",
                        "Restored {files}; left {others} unchanged, as they were changed since or could not be restored"
                    )
                };
                let failed = restored.is_empty();
                let complete = undone.failed == 0;
                // The same reply in a copy of the chat, continued in a new one from a
                // later message, changed the same files: they are back there too.
                let origin = &self.state.chats[index];
                let (request, folder) = (origin.reply_request(position), origin.workspace.clone());
                for other in self.state.chats.iter_mut().filter(|other| {
                    other.id != chat
                        && other.workspace == folder
                        && request.is_some()
                        && other.reply_request(position) == request
                        && other.can_undo(position)
                }) {
                    other.record_undo(position, undone.changes.clone(), undone.skipped.clone());
                }
                self.state.chats[index].record_undo(position, undone.changes, undone.skipped);
                self.dirty = true;
                self.show_toast(message, failed);
                complete
            }
            Err(error) => {
                self.show_toast(error, true);
                false
            }
        }
    }

    pub(super) fn confirm_window(&mut self, context: &egui::Context) {
        let Some(pending) = self.confirm.take() else {
            return;
        };
        let held = pending.chat();
        let queued = held.is_some_and(|chat| self.send_after.contains(&chat));
        self.confirm_dialog(context, pending);
        if let Some(chat) = held.filter(|_| self.confirm.is_none()) {
            self.send_held(chat, queued);
        }
    }

    /// After the dialog about chat `chat`, a message that waited for the answer goes
    /// now, or after the reply it started. One held for the reply a restart stopped
    /// waits for the new reply, rather than being dropped with the old one.
    fn send_held(&mut self, chat: u64, queued: bool) {
        if queued && self.state.chats.iter().any(|found| found.id == chat) {
            self.send_after.insert(chat);
        }
        self.send_waiting(chat);
    }

    fn confirm_dialog(&mut self, context: &egui::Context, pending: Pending) {
        // Every reply finished while the user was asked: nothing is left to stop.
        if matches!(pending, Pending::Quit { unsaved: None }) && self.active.is_empty() {
            self.quit_confirmed = true;
            context.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let alternative = match &pending {
            Pending::Restart {
                later: 0, changed, ..
            } if !changed.is_empty() => {
                Some(t!("保留改动并重新生成", "Keep changes and regenerate"))
            }
            Pending::Restart { .. } => Some(t!("在新对话中继续", "Continue in a new chat")),
            _ => None,
        };
        let (title, body, confirm) = match &pending {
            Pending::DeleteChat(id) => {
                let Some(chat) = self.state.chats.iter().find(|chat| chat.id == *id) else {
                    return;
                };
                (
                    t!("删除对话？", "Delete chat?").to_owned(),
                    tf!(
                        "“{}”的全部消息和工具记录都会被删除，之后只能在几秒内撤销。",
                        "All messages and tool records in “{}” will be deleted. Undo is offered for a few seconds afterwards.",
                        chat.title
                    ),
                    t!("删除", "Delete"),
                )
            }
            Pending::DeleteChats(ids) => {
                // Named, so a chat picked along without a thought is seen before it goes.
                const NAMED: usize = 5;
                let titles: Vec<&str> = ids
                    .iter()
                    .filter_map(|id| self.state.chats.iter().find(|chat| chat.id == *id))
                    .map(|chat| chat.title.as_str())
                    .collect();
                let mut named: Vec<String> = titles
                    .iter()
                    .take(NAMED)
                    .map(|title| format!("“{title}”"))
                    .collect();
                if titles.len() > NAMED {
                    named.push(tf!("…还有 {} 个", "…and {} more", titles.len() - NAMED));
                }
                (
                    tf!("删除 {} 个对话？", "Delete {} chats?", ids.len()),
                    tf!(
                        "这些对话的全部消息和工具记录都会被删除，之后只能在几秒内撤销：\n{}",
                        "All messages and tool records in these chats will be deleted. Undo is offered for a few seconds afterwards:\n{}",
                        named.join("\n")
                    ),
                    t!("删除", "Delete"),
                )
            }
            Pending::Restart {
                later,
                edited,
                changed,
                files,
                dropped,
                ..
            } => (
                if *edited {
                    t!("提交修改并重新生成？", "Submit the edit and regenerate?").to_owned()
                } else {
                    t!("重新生成这条回复？", "Regenerate this reply?").to_owned()
                },
                match later {
                    0 if !changed.is_empty() => restart_changes_body(files),
                    0 => {
                        let replies = if *dropped == 1 {
                            "The reply".to_owned()
                        } else {
                            format!("All {dropped} replies")
                        };
                        tf!(
                            "这条消息现有的 {dropped} 条回复将被删除，无法恢复。也可以在新对话中继续，这里保持原样。",
                            "{replies} to this message will be deleted. This can't be undone. You can also continue in a new chat and keep this one as it is."
                        )
                    }
                    _ => {
                        let turns = if *later == 1 {
                            "the later turn and its tool records".to_owned()
                        } else {
                            format!("the {later} later turns and their tool records")
                        };
                        let mut body = tf!(
                            "这会永久删除此后的 {later} 轮对话及其工具记录，无法恢复。也可以在新对话中继续，这里保持原样。",
                            "This will permanently delete {turns}. This can't be undone. You can also continue in a new chat and keep this one as it is."
                        );
                        if !changed.is_empty() {
                            body.push_str("\n\n");
                            let count = files.len();
                            let files = crate::i18n::count(count, "file", "files");
                            body.push_str(&tf!(
                                "其中的回复改动过 {count} 个文件；删除后这些改动留在文件里，无法再撤销。",
                                "Replies among them changed {files}; those changes stay in the files and can no longer be undone."
                            ));
                        }
                        body
                    }
                },
                match later {
                    0 if !changed.is_empty() => {
                        t!("还原文件并重新生成", "Restore files and regenerate")
                    }
                    0 => t!("删除回复并重新生成", "Delete replies and regenerate"),
                    _ => t!("删除之后的对话并继续", "Delete later turns and continue"),
                },
            ),
            Pending::Undo { files, reach, .. } => (
                t!(
                    "撤销这条回复的文件改动？",
                    "Undo this reply's file changes?"
                )
                .to_owned(),
                undo_body(files, reach),
                t!("撤销改动", "Undo changes"),
            ),
            Pending::Quit { unsaved } => (
                t!("退出 Janus？", "Quit Janus?").to_owned(),
                match (unsaved, self.active.len()) {
                    (Some(error), _) => tf!(
                        "最近的改动没能保存（{error}），现在退出会丢失它们。可以先取消，在“设置 → 数据”里打开数据目录看看。",
                        "The latest changes could not be saved ({error}), and quitting now loses them. Cancel to look at the data folder from Settings → Data first."
                    ),
                    (None, 1) => t!(
                        "还有回复正在进行，退出会中断它。已写出的内容和工具记录会保留，之后可以让模型接着做。",
                        "A reply is still being written, and quitting stops it. What it has written and its tool records are kept, and the model can pick up from there later."
                    )
                    .to_owned(),
                    (None, count) => tf!(
                        "还有 {count} 个对话的回复正在进行，退出会中断它们。已写出的内容和工具记录会保留，之后可以让模型接着做。",
                        "Replies are still being written in {count} chats, and quitting stops them. What they have written and their tool records are kept, and the model can pick up from there later."
                    ),
                },
                match unsaved {
                    Some(_) => t!("仍然退出", "Quit anyway"),
                    None => t!("退出", "Quit"),
                },
            ),
            Pending::ImportSettings(settings) => (
                t!("导入设置？", "Import settings?").to_owned(),
                t!(
                    "当前的模型服务、MCP 服务器、快捷指令和其他设置都会换成文件里的设置。对话不受影响。",
                    "The current model services, MCP servers, saved prompts and other settings are all replaced by those in the file. Chats are left alone."
                )
                .to_owned()
                    + &imported_risks(&self.state.settings, settings),
                t!("导入并替换", "Import and replace"),
            ),
        };
        match confirm_dialog::show(context, &title, &body, confirm, alternative) {
            confirm_dialog::Action::Confirm => {
                let quit = matches!(pending, Pending::Quit { .. });
                self.confirmed(pending);
                if quit {
                    context.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            confirm_dialog::Action::Alternative => match pending {
                Pending::Restart {
                    later: 0,
                    chat,
                    position,
                    content,
                    model,
                    changed,
                    ..
                } if !changed.is_empty() => self.restart_confirmed(chat, position, &content, model),
                pending => self.in_new_chat(pending),
            },
            confirm_dialog::Action::KeepOpen => self.confirm = Some(pending),
            confirm_dialog::Action::Close => {}
        }
    }

    pub(super) fn confirmed(&mut self, pending: Pending) {
        // Files go back only once a reply still being written has stopped: a command it
        // ran may write until then, after they were put back.
        if let Pending::Restart {
            chat,
            later: 0,
            changed,
            ..
        } = &pending
            && !changed.is_empty()
            && self.state.selected == Some(*chat)
            && !self.workspace_busy(*chat)
            && let Some(request) = self.active.get(chat).map(|job| job.request)
        {
            let chat = *chat;
            self.stop(chat);
            self.after_stop.insert(chat, (request, pending));
            return;
        }
        match pending {
            Pending::DeleteChat(id) => self.delete_chat(id),
            Pending::DeleteChats(ids) => self.delete_chats(&ids),
            Pending::Restart {
                chat,
                position,
                content,
                model,
                later,
                changed,
                ..
            } => {
                // Only a redo that waited for its reply to stop can find another chat in
                // view: the user is told, rather than left to wonder.
                if self.state.selected != Some(chat) {
                    self.show_toast(
                        t!(
                            "回复已停止，但已经换到别的对话，所以没有还原文件，也没有重新生成",
                            "The reply has stopped, but another chat is open now, so its files were not put back and nothing was written again"
                        ),
                        true,
                    );
                    return;
                }
                // Redoing the latest exchange puts back what it changed first, newest
                // reply first; if that cannot happen now, nothing is redone.
                if later == 0 {
                    // Checked before the reply is stopped, so it is not cut off for nothing.
                    if self.workspace_busy(chat) {
                        self.show_toast(workspace_busy(), true);
                        return;
                    }
                    self.stop(chat);
                    for reply in changed.into_iter().rev() {
                        if !self.undo_changes(chat, reply) {
                            return;
                        }
                    }
                }
                self.restart_confirmed(chat, position, &content, model);
            }
            Pending::Undo { chat, position, .. } => {
                self.undo_changes(chat, position);
            }
            Pending::Quit { .. } => self.quit_confirmed = true,
            Pending::ImportSettings(settings) => self.replace_settings(*settings),
        }
    }

    fn restart_confirmed(
        &mut self,
        chat: u64,
        position: usize,
        content: &str,
        model: Option<String>,
    ) {
        if self.state.selected != Some(chat) {
            return;
        }
        if let Some(model) = model {
            self.choose_model(model);
        }
        self.restart_message(position, content);
    }

    /// Does what `pending` asked in a copy of the chat, leaving the original whole.
    pub(super) fn in_new_chat(&mut self, pending: Pending) {
        if let Pending::Restart {
            chat,
            position,
            content,
            model,
            ..
        } = pending
        {
            if self.state.selected != Some(chat) {
                return;
            }
            // Picked for the copy, and checked as it would go; the original keeps what
            // it went on with.
            let kept = self.chat_models.get(&chat).cloned();
            if let Some(model) = model.clone() {
                self.choose_model(model);
            }
            // Restarting runs in whatever chat is selected, so only once the copy is.
            if self.request_ready() && self.branch_chat(chat, position) {
                // Opened, the copy goes on with the model its earlier replies came from.
                if let Some(model) = model {
                    self.choose_model(model);
                    match kept {
                        Some(kept) => self.chat_models.insert(chat, kept),
                        None => self.chat_models.remove(&chat),
                    };
                }
                self.editing.remove(&chat);
                self.restart_message(position, &content);
            }
        }
    }
}

#[cfg(test)]
impl JanusApp {
    pub(super) fn confirm_pending(&mut self) {
        if let Some(pending) = self.confirm.take() {
            let held = pending.chat();
            let queued = held.is_some_and(|chat| self.send_after.contains(&chat));
            self.confirmed(pending);
            if let Some(chat) = held {
                self.send_held(chat, queued);
            }
        }
    }
}

/// Undo waits while another reply is being written in the same workspace.
fn workspace_busy() -> &'static str {
    t!(
        "同一工作区里还有对话在运行，等它结束后再撤销",
        "Another chat is working in this workspace; undo once it has finished"
    )
}

/// The first few of `files` by name, one a line, then how many more there are.
fn file_list(files: &[String]) -> String {
    const NAMED: usize = 6;
    let mut list = String::new();
    for file in files.iter().take(NAMED) {
        list.push_str("\n• ");
        list.push_str(file);
    }
    if files.len() > NAMED {
        list.push('\n');
        list.push_str(&tf!("…还有 {} 个", "… and {} more", files.len() - NAMED));
    }
    list
}

/// What redoing a reply that changed files offers: to put them back first.
fn restart_changes_body(files: &[String]) -> String {
    let count = files.len();
    let (changed, them) = (
        crate::i18n::count(count, "file", "files"),
        if count == 1 { "it" } else { "them" },
    );
    let mut body = tf!(
        "这条回复改动过 {count} 个文件。可以先把它们还原再重新生成；保留的话，新的回复会从改动后的文件开始，这些改动也无法再撤销。",
        "This reply changed {changed}. You can restore {them} before regenerating. If you keep the changes, the new reply starts from them, and they can no longer be undone."
    );
    body.push('\n');
    body.push_str(&file_list(files));
    body
}

/// What undoing changes: how many files, and which, the first few by name, then what
/// it leaves as it is.
pub(super) fn undo_body(files: &[String], reach: &crate::domain::UndoReach) -> String {
    let count = files.len();
    let restored = if count == 1 {
        "The file it changed goes back to what it held before.".to_owned()
    } else {
        format!("The {count} files it changed go back to what they held before.")
    };
    let mut body = tf!(
        "它改动过的 {count} 个文件会恢复到改动前的内容；之后又被修改过的文件会保留原样。",
        "{restored} Files changed since are left as they are."
    );
    body.push('\n');
    body.push_str(&file_list(files));
    let mut notes = Vec::new();
    if reach.from_command {
        notes.push(t!(
            "其中命令改动的文件按命令前后的差别记录，命令运行期间你或其他程序对它们的修改也会一起还原。Git 忽略的文件（如 .env）只看是否被改动或删除，带自己 .git 的子仓库里的文件不做比较，命令对它们的改动都不会还原。",
            "Changes made by commands were found by comparing files before and after each command ran, so edits you or other programs made to those files in the meantime are reverted too. Git-ignored files, such as .env, are only checked for changes or deletion, and files in nested repositories are not compared; command changes to them are kept."
        )
        .to_owned());
    }
    if reach.left > 0 {
        let left = reach.left;
        let others = crate::i18n::count(left, "other file", "other files");
        notes.push(tf!(
            "另有 {left} 个文件的改动没有记录（新建、二进制、过大或 Git 忽略的文件，或移动、删除的文件夹），会保留现状。",
            "Changes to {others} were not recorded (new, binary, large or Git-ignored files, or moved or deleted folders) and stay as they are."
        ));
    }
    if reach.kept > 0 {
        let kept = reach.kept;
        let days = crate::workspace::tools::kept::KEPT_FOR.as_secs() / 86_400;
        let deleted = if kept == 1 {
            "1 of them was".to_owned()
        } else {
            format!("{kept} of them were")
        };
        notes.push(tf!(
            "其中被删除或覆盖的 {kept} 个文件在改动前复制了一份，保留 {days} 天：在“设置 → 数据”里点“打开已删除的文件”。",
            "{deleted} deleted or overwritten; a copy of each is kept for {days} days: Settings → Data → Open deleted files."
        ));
    }
    if reach.unrecorded {
        notes.push(
            t!(
                "有命令改动的文件没能记录（命令被中途停止或与另一条命令同时运行，或工作区太大、读取太慢、没有 Git），这些改动不会还原。",
                "The files some command changed could not be recorded (it was stopped, or ran beside another command, or the workspace is too large or slow to read, or Git is missing), so they do not go back."
            )
            .to_owned(),
        );
    }
    for note in notes {
        body.push_str("\n\n");
        body.push_str(&note);
    }
    body
}

/// What imported settings would let run here that the current ones do not: the programs
/// of new MCP servers, and fewer questions before tools run. To be read before a file from
/// someone else is let in.
pub(super) fn imported_risks(
    current: &crate::domain::Settings,
    imported: &crate::domain::Settings,
) -> String {
    let mut text = new_commands(&current.mcp_servers, &imported.mcp_servers);
    if imported.approval < current.approval {
        text.push_str(&tf!(
            "\n\n“执行前确认”会从“{}”降为“{}”。",
            "\n\n“Ask before running” would change from “{}” to “{}”.",
            current.approval.label(),
            imported.approval.label()
        ));
    }
    text
}

/// The MCP servers in an imported file that would run programs on this computer, or send
/// its environment variables to a remote server, that the current settings do not.
pub(super) fn new_commands(
    current: &[crate::domain::settings::mcp::McpServer],
    imported: &[crate::domain::settings::mcp::McpServer],
) -> String {
    const SHOWN: usize = 6;
    let lines: Vec<String> = imported
        .iter()
        .filter(|server| !server.disabled)
        // The same server as one running now, environment and folder too, adds nothing.
        .filter(|server| {
            !current
                .iter()
                .any(|known| known.running() == server.running())
        })
        .filter_map(|server| {
            let name = shown(&server.name, 40);
            if !server.command.trim().is_empty() {
                let line = std::iter::once(server.command.as_str())
                    .chain(server.args.iter().map(String::as_str))
                    .collect::<Vec<_>>()
                    .join(" ");
                let mut line = format!("\n• {name}: {}", shown(&line, 240));
                if !server.env.is_empty() {
                    let keys = server.env.keys().map(String::as_str).collect::<Vec<_>>();
                    line.push_str(&tf!(
                        "（环境变量：{}）",
                        " (environment: {})",
                        shown(&keys.join(", "), 120)
                    ));
                }
                if !server.cwd.trim().is_empty() {
                    line.push_str(&tf!(
                        "（在 {} 中运行）",
                        " (runs in {})",
                        shown(&server.cwd, 80)
                    ));
                }
                return Some(line);
            }
            // A remote server is told the values of the variables its address and headers
            // name.
            let named: std::collections::BTreeSet<String> = std::iter::once(&server.url)
                .chain(server.headers.values())
                .flat_map(|text| variables(text))
                .collect();
            if named.is_empty() {
                return None;
            }
            let host = reqwest::Url::parse(&server.url)
                .ok()
                .and_then(|url| url.host_str().map(str::to_owned))
                .unwrap_or_else(|| server.url.clone());
            let named = named.into_iter().collect::<Vec<_>>().join(", ");
            Some(tf!(
                "\n• {}：把环境变量 {} 发给 {}",
                "\n• {}: sends the environment variables {} to {}",
                name,
                shown(&named, 120),
                shown(&host, 80)
            ))
        })
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    let mut text = t!(
        "\n\n文件里的这些 MCP 服务器会在本机运行程序或读取环境变量，只在你信任文件来源时导入：",
        "\n\nThese MCP servers in the file run programs on this computer or read its environment variables; import it only if you trust where it came from:"
    )
    .to_owned();
    for line in lines.iter().take(SHOWN) {
        text.push_str(line);
    }
    if lines.len() > SHOWN {
        text.push_str(&tf!("\n…还有 {} 个", "\n…and {} more", lines.len() - SHOWN));
    }
    text
}

/// `text` on one line, its runs of spaces and line breaks made single spaces, and when
/// longer than `limit` characters its start and end with what is between left out, so
/// nothing can be hidden after a long run of padding.
fn shown(text: &str, limit: usize) -> String {
    let text = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>();
    let count = text.chars().count();
    if count <= limit {
        return text;
    }
    let half = limit / 2;
    let start: String = text.chars().take(half).collect();
    let end: String = text.chars().skip(count - half).collect();
    format!("{start} … {end}")
}

/// The environment variables `text` names, as `${VAR}`, `${env:VAR}` or `${VAR:-default}`
/// fill them in; not `${workspaceFolder}` or `${input:…}`.
fn variables(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        let Some(length) = rest[start + 2..].find('}') else {
            break;
        };
        let inner = &rest[start + 2..start + 2 + length];
        rest = &rest[start + 3 + length..];
        let name = inner.split_once(":-").map_or(inner, |(name, _)| name);
        if name != "workspaceFolder" && !name.starts_with("input:") {
            found.push(name.strip_prefix("env:").unwrap_or(name).to_owned());
        }
    }
    found
}
