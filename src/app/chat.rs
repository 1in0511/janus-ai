use super::{Active, JanusApp};
use crate::{
    agent, domain::Role, ui::components::message_editor::MessageEdit, workspace::Workspace,
};

impl JanusApp {
    /// Sends `text` from the message field of the chat in view. An earlier message being
    /// edited there is closed once it goes; messages sent on their own, after a reply or
    /// the pages they link to, leave an edit open.
    pub(super) fn start(&mut self, text: String) {
        if let Some(id) = self.state.selected {
            let started = self
                .state
                .chats
                .iter()
                .find(|chat| chat.id == id)
                .map(|chat| chat.messages.len());
            self.start_in(id, text);
            let sent = self
                .state
                .chats
                .iter()
                .find(|chat| chat.id == id)
                .map(|chat| chat.messages.len())
                != started;
            if sent {
                self.editing.remove(&id);
            }
        }
    }

    /// Sends the message waiting in chat `id` for its reply, once the reply is over
    /// and the attachments being added are in.
    pub(super) fn send_waiting(&mut self, id: u64) {
        // While the user is asked about restarting or undoing in this chat, the message
        // waits: the dialog counted the turns it would delete without it, and closing
        // the dialog sends it.
        if self.active.contains_key(&id)
            || self.attachments_loading.contains(&id)
            || self.confirm_holds(id)
            || self.after_stop.contains_key(&id)
            || !self.send_after.remove(&id)
        {
            return;
        }
        let Some(draft) = self
            .state
            .chats
            .iter()
            .find(|chat| chat.id == id)
            .map(|chat| chat.draft.clone())
        else {
            return;
        };
        // In a chat out of view, or with Settings open, a missing service or model is
        // only reported: the settings or the model menu would open over another chat,
        // or wait behind Settings.
        let settings = &self.state.settings;
        let model = self.model_of(id);
        if (self.state.selected != Some(id) || self.page != crate::ui::pages::Page::Chat)
            && (!settings
                .services()
                .any(|service| settings.service_available(service))
                || model.trim().is_empty()
                || self.next_route_for(Some(id), &model).is_none())
        {
            self.show_toast(
                t!(
                    "排队的消息没有发出：没有可用的模型服务或模型，消息留在输入框里",
                    "The queued message was not sent: no model service or model is available. It is still in the message box."
                ),
                true,
            );
            return;
        }
        // Sent on its own, it leaves the cursor where the user is typing now.
        let focus = self.focus_input;
        self.start_in(id, draft);
        self.focus_input = focus;
    }

    /// Sends `text`, with the draft's attachments and saved prompt, in chat `id`, which
    /// need not be the one in view.
    pub(super) fn start_in(&mut self, id: u64, text: String) {
        let Some(index) = self.state.chats.iter().position(|chat| chat.id == id) else {
            return;
        };
        let chat = &self.state.chats[index];
        if (text.trim().is_empty()
            && chat.draft_attachments.is_empty()
            && chat.draft_command.is_none())
            || self.attachments_loading.contains(&id)
        {
            return;
        }
        if !self.ready_for(Some(index)) {
            return;
        }
        // A message sent while a reply is written cuts it off, also when it first waits
        // for the pages it links to.
        if self.active.contains_key(&id) {
            self.stop(id);
        }
        if self.read_links(index, &text) {
            return;
        }
        self.send_after.remove(&id);
        self.links_read.remove(&id);
        let chat = &mut self.state.chats[index];
        let command = chat.draft_command.take();
        chat.begin_command(text, command);
        chat.draft.clear();
        self.start_request(id);
    }

    /// Asks the model to go on from a reply that stopped at its output limit. The
    /// draft being written, and its attachments, stay where they are.
    pub(super) fn continue_reply(&mut self) {
        let Some(index) = self.current_index() else {
            return;
        };
        let id = self.state.chats[index].id;
        if self.active.contains_key(&id) || !self.request_ready() {
            return;
        }
        let chat = &mut self.state.chats[index];
        let attachments = std::mem::take(&mut chat.draft_attachments);
        chat.begin_command(t!("继续", "Continue").into(), None);
        chat.draft_attachments = attachments;
        // An edit open in another chat stays open there.
        self.editing.remove(&id);
        self.start_request(id);
    }

    pub(super) fn request_ready(&mut self) -> bool {
        self.ready_for(self.current_index())
    }

    /// Whether a request can start in the chat at `index`: its workspace is there, and a
    /// service and model are set up.
    fn ready_for(&mut self, index: Option<usize>) -> bool {
        if let Some(index) = index
            && let Err(error) = Workspace::restore(self.state.chats[index].workspace.as_deref())
        {
            self.show_toast(error, true);
            return false;
        }
        let settings = &self.state.settings;
        if !settings
            .services()
            .any(|service| settings.service_available(service))
        {
            self.open_service_settings();
            self.show_toast(
                t!(
                    "先添加一个模型服务，填好 API 根地址和密钥后就能开始对话。",
                    "Add a model service with its API URL and key, then you can start chatting."
                ),
                false,
            );
            return false;
        }
        let id = index.map(|index| self.state.chats[index].id);
        if settings.selected_model().trim().is_empty() || self.next_route(id).is_none() {
            self.model_menu_requested = true;
            return false;
        }
        true
    }

    fn start_request(&mut self, id: u64) {
        // Whatever waited for a stopped reply is passed over by the new one.
        self.after_stop.remove(&id);
        let model = self.model_of(id);
        let Some(mut settings) = self.take_route_for(id, &model) else {
            return;
        };
        // The chat goes on with it, whichever chat is in view when its next message,
        // queued, goes.
        self.chat_models.insert(id, model);
        settings.other_services = self
            .state
            .settings
            .services()
            .filter(|s| s.id != settings.id)
            .cloned()
            .collect();
        let Some(chat) = self.state.chats.iter().find(|chat| chat.id == id) else {
            return;
        };
        settings.add_chat_instructions(&chat.instructions);
        if chat.workspace.is_some() && self.state.settings.preferences.read_only {
            settings.make_read_only();
        }
        let workspace = match Workspace::restore(chat.workspace.as_deref()) {
            Ok(workspace) => workspace,
            Err(error) => {
                if let Some(chat) = self.state.chats.iter_mut().find(|chat| chat.id == id) {
                    chat.finish(Some(error.clone()));
                }
                self.show_toast(error, true);
                self.dirty = true;
                return;
            }
        }
        .map(|mut workspace| {
            workspace.network = self.state.settings.network.clone();
            workspace.guest = self
                .store
                .as_ref()
                .map(|store| store.sandbox_directory(&workspace.root));
            workspace.snapshots = self
                .store
                .as_ref()
                .map(|store| store.snapshot_directory(&workspace.root));
            workspace.outputs = self.store.as_ref().map(|store| store.output_directory(id));
            workspace
        });
        self.next_request += 1;
        let demand = chat.context();
        // A chat without a workspace still gets the MCP servers' tools.
        let connectors = self.state.settings.mcp_servers.iter().any(|s| !s.disabled)
            && !self.state.settings.disabled_tool_groups.contains("mcp");
        if self
            .tool_sessions
            .get(&id)
            .is_some_and(|tools| tools.connectors_only() != workspace.is_none())
            && let Some(tools) = self.tool_sessions.remove(&id)
        {
            self.release_tools(&tools);
        }
        let tools = match &workspace {
            Some(workspace) => Some(
                self.tool_sessions
                    .entry(id)
                    .or_insert_with(|| agent::SessionTools::new(workspace.clone()))
                    .clone(),
            ),
            None if connectors => match self.tool_sessions.get(&id) {
                Some(tools) => Some(tools.clone()),
                None => agent::SessionTools::connectors().ok().inspect(|tools| {
                    self.tool_sessions.insert(id, tools.clone());
                }),
            },
            None => None,
        };
        if let Some(tools) = &tools {
            tools.set_network(&self.state.settings.network);
        }
        let request = self.next_request;
        self.state
            .chats
            .iter_mut()
            .find(|chat| chat.id == id)
            .unwrap()
            .start_trace(request);
        let mut route = settings.clone();
        route.other_services.clear();
        let cancel = agent::spawn_request(
            settings,
            demand,
            workspace,
            agent::RequestEvents {
                chat: id,
                request,
                emit: self.emit.clone(),
            },
            tools,
        );
        self.active
            .insert(id, Active::reply(request, cancel).routed(route));
        self.dirty = true;
        // A message that waited for a reply in another chat leaves the cursor alone.
        self.focus_input |= self.state.selected == Some(id);
    }

    pub(super) fn edit_message(&mut self, position: usize) {
        let Some(index) = self.current_index() else {
            return;
        };
        let chat = &self.state.chats[index];
        let idle = !self.active.contains_key(&chat.id);
        let Some(message) = chat
            .messages
            .get(position)
            .filter(|m| m.role == Role::User || m.role == Role::Assistant && idle)
        else {
            return;
        };
        // Asked again for the message already being edited, the editor takes the
        // cursor back with what was typed in it.
        let content = match self.editing.get(&chat.id) {
            Some(edit) if edit.position == position => edit.content.clone(),
            _ => message.content.clone(),
        };
        self.editing.insert(
            chat.id,
            MessageEdit {
                chat: chat.id,
                position,
                content,
                focus: true,
            },
        );
        self.focus_input = false;
    }

    pub(super) fn prepare_restart(&mut self, position: usize, content: &str) -> Option<u64> {
        let index = self.current_index()?;
        if !self.state.chats[index]
            .messages
            .get(position)
            .is_some_and(|message| {
                message.role == Role::User
                    && (!content.trim().is_empty()
                        || !message.attachments.is_empty()
                        || self.state.chats[index].commands.contains_key(&position))
            })
            || !self.request_ready()
        {
            return None;
        }
        let chat = &self.state.chats[index];
        let id = chat.id;
        self.stop(id);
        self.state.chats[index].restart_from(position, content)?;
        self.stop_unnamed_processes(id);
        self.editing.remove(&id);
        self.dirty = true;
        Some(id)
    }

    /// Stops the processes the chat no longer names: those the replies a restart
    /// dropped started go with them, while a dev server a kept turn started, which the
    /// next reply may go on using, keeps running.
    fn stop_unnamed_processes(&self, id: u64) {
        let (Some(tools), Some(chat)) = (
            self.tool_sessions.get(&id),
            self.state.chats.iter().find(|chat| chat.id == id),
        ) else {
            return;
        };
        for process in tools.terminals().ids() {
            let quoted = format!("\"{process}\"");
            let named = chat
                .traces
                .iter()
                .flat_map(|trace| &trace.steps)
                .any(|step| step.output.contains(&quoted) || step.arguments.contains(&quoted));
            if !named {
                let _ = tools.terminals().stop(&process);
            }
        }
    }

    pub(super) fn restart_message(&mut self, position: usize, content: &str) {
        if let Some(id) = self.prepare_restart(position, content) {
            self.start_request(id);
        }
    }

    pub(super) fn stop(&mut self, id: u64) {
        self.questions.remove(&id);
        // A stopped reply sends nothing after it; the message stays in the field.
        self.send_after.remove(&id);
        // The request's calls end with it, and so do the processes it started; the tool
        // session stays, so a dev server an earlier request started keeps running for
        // the next one.
        if let Some(job) = self.active.remove(&id) {
            let _ = job.cancel.send(());
            if let Some(chat) = self.state.chats.iter_mut().find(|c| c.id == id) {
                chat.finish(None);
            }
            self.dirty = true;
        }
    }
}
