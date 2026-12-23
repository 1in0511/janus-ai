use super::JanusApp;
use crate::{domain::Chat, ui::components::message_editor::MessageEdit};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

/// Chats just deleted, which the notice saying so can put back until `until`: each
/// with its place in the list when it was taken out, in the order they were.
pub(super) struct Deleted {
    pub chats: Vec<(usize, Chat)>,
    pub until: Instant,
    /// What each had going outside it, given back with it.
    pub kept: HashMap<u64, Kept>,
}

/// What a deleted chat had going besides what it holds.
pub(super) struct Kept {
    /// The message being edited in it.
    pub edit: Option<MessageEdit>,
    /// The files being read for its draft, which join it once read.
    pub load: Option<u64>,
}

impl JanusApp {
    pub(super) fn current_index(&self) -> Option<usize> {
        self.state
            .selected
            .and_then(|id| self.state.chats.iter().position(|c| c.id == id))
    }

    pub(super) fn new_chat(&mut self) {
        self.close_preferences();
        // Chats picked in the sidebar are let go once another is opened.
        self.marked.clear();
        if let Some(chat) = self
            .state
            .chats
            .iter()
            .find(|c| c.is_blank() && !self.active.contains_key(&c.id))
        {
            self.state.selected = Some(chat.id);
        } else {
            let id = self.next_chat;
            self.next_chat += 1;
            self.state.chats.push(Chat::new(id));
            self.state.selected = Some(id);
        }
        self.focus_input = true;
        self.dirty = true;
    }

    /// A new chat in the open chat's folder, so work in one project goes on there; a
    /// plain one where the open chat has no folder.
    pub(super) fn new_chat_beside(&mut self) {
        let folder = self
            .current_index()
            .and_then(|index| self.state.chats[index].workspace.clone());
        match folder {
            Some(folder) => self.open_folder(&folder),
            None => self.new_chat(),
        }
    }

    /// Opens a new chat holding the chat `id` up to the reply at `position`, so the
    /// conversation can go another way without losing what came after.
    /// Returns whether the new chat was made.
    pub(super) fn branch_chat(&mut self, id: u64, position: usize) -> bool {
        let Some(branch) = self
            .state
            .chats
            .iter()
            .find(|chat| chat.id == id)
            .and_then(|chat| chat.branch(self.next_chat, position))
        else {
            return false;
        };
        self.next_chat += 1;
        if let Some(store) = &self.store {
            let (from, to) = (id, branch.id);
            crate::workspace::outputs::share(
                &store.output_directory(from),
                &store.output_directory(to),
            );
        }
        let id = branch.id;
        self.state.chats.push(branch);
        self.select_chat(id);
        self.focus_input = true;
        self.dirty = true;
        true
    }

    pub(super) fn focus_current_input(&mut self) {
        self.focus_input = true;
        if let Some(edit) = self.state.selected.and_then(|id| self.editing.get_mut(&id)) {
            edit.focus = true;
            self.focus_input = false;
        }
    }

    pub(super) fn select_chat(&mut self, id: u64) {
        self.close_preferences();
        self.marked.clear();
        self.state.selected = Some(id);
        self.chat_model(id);
        self.focus_current_input();
        self.dirty = true;
    }

    /// Picks the model chat `id` went on with: the one picked in it this session, or
    /// else the one that last answered in it, where it is still offered. A chat opened
    /// again does not go on with whatever another chat was using.
    fn chat_model(&mut self, id: u64) {
        let Some(model) = self.kept_model(id) else {
            return;
        };
        if model != self.state.settings.selected_model() {
            self.state.settings.chat_model.clone_from(&model);
            self.settings_draft.chat_model = model;
        }
    }

    /// The model chat `id` went on with, where it is still offered: the one picked in it
    /// this session, or else the one that last answered in it.
    fn kept_model(&self, id: u64) -> Option<String> {
        let model = self.chat_models.get(&id).cloned().or_else(|| {
            let chat = self.state.chats.iter().find(|chat| chat.id == id)?;
            chat.last_model().map(str::to_owned)
        })?;
        self.state
            .settings
            .model_names()
            .contains(&model)
            .then_some(model)
    }

    /// The model a request in chat `id` goes to: the one in use for the chat in view,
    /// and for another, as a message queued there that goes when its reply ends, the
    /// one it went on with, not the one of the chat the user has opened since.
    pub(super) fn model_of(&self, id: u64) -> String {
        match self.state.selected == Some(id) {
            true => None,
            false => self.kept_model(id),
        }
        .unwrap_or_else(|| self.state.settings.selected_model().to_owned())
    }

    /// Ends a chat's tools, and the MCP servers of its folder once no other chat's
    /// tools use them; a later request there starts them again.
    pub(super) fn release_tools(&self, tools: &crate::agent::SessionTools) {
        tools.shutdown();
        let root = tools.mcp_root();
        if !self
            .tool_sessions
            .values()
            .any(|other| other.mcp_root() == root)
        {
            crate::agent::mcp::stop_root(&root);
        }
    }

    pub(super) fn delete_chat(&mut self, id: u64) {
        self.delete_chats(&[id]);
    }

    pub(super) fn delete_chats(&mut self, ids: &[u64]) {
        let mut deleted = Vec::new();
        let mut kept = HashMap::new();
        for &id in ids {
            if let Some((place, chat, going)) = self.take_chat(id) {
                deleted.push((place, chat));
                kept.insert(id, going);
            }
        }
        if deleted.is_empty() {
            return;
        }
        self.marked.retain(|id| !ids.contains(id));
        let until = Instant::now() + Duration::from_secs(8);
        match &mut self.deleted {
            // Chats deleted while the notice for earlier ones is up join them, so
            // Undo still brings back every one.
            Some(earlier) if earlier.until > Instant::now() => {
                earlier.chats.extend(deleted);
                earlier.kept.extend(kept);
                earlier.until = until;
            }
            _ => {
                self.deleted = Some(Deleted {
                    chats: deleted,
                    until,
                    kept,
                })
            }
        }
        if self.state.selected.is_some_and(|id| ids.contains(&id)) {
            self.state.selected = None;
            self.new_chat();
        }
        self.dirty = true;
    }

    /// Takes a chat out of the list, ending what it had going, with the place it had
    /// and what Undo would give back.
    fn take_chat(&mut self, id: u64) -> Option<(usize, Chat, Kept)> {
        let index = self.state.chats.iter().position(|chat| chat.id == id)?;
        let kept = Kept {
            edit: self.editing.remove(&id),
            load: self.attachment_loads.remove(&id),
        };
        self.stop(id);
        if let Some(tools) = self.tool_sessions.remove(&id) {
            self.release_tools(&tools);
        }
        // Files dropped while it was reading, such as a large pasted picture, would stay
        // in memory until quitting.
        self.waiting_inputs.remove(&id);
        self.attachments_loading.remove(&id);
        self.links_reading.remove(&id);
        self.links_read.remove(&id);
        Some((index, self.state.chats.remove(index), kept))
    }

    /// Puts back the chats deleted last, while their notice is still up, each in its
    /// place, and opens the first.
    pub(super) fn undo_delete(&mut self) {
        let Some(Deleted { chats, kept, .. }) = self.deleted.take() else {
            return;
        };
        // An edit comes back as it was left, and files still being read are waited for
        // again, so the message does not go without them.
        for (id, kept) in kept {
            if let Some(edit) = kept.edit {
                self.editing.insert(id, edit);
            }
            if let Some(load) = kept.load {
                self.attachment_loads.insert(id, load);
                self.attachments_loading.insert(id);
            }
        }
        let first = chats.first().map(|(_, chat)| chat.id);
        // Last taken out, first put back: each goes where it was when it was taken.
        for (index, chat) in chats.into_iter().rev() {
            self.state
                .chats
                .insert(index.min(self.state.chats.len()), chat);
        }
        if let Some(id) = first {
            self.select_chat(id);
        }
    }
}
