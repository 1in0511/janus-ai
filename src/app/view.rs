use super::JanusApp;
use super::Page;
use crate::ui::{
    components::{
        composer, context_panel, instructions_dialog, model_picker, question, rename_dialog,
        sent_dialog,
        toast::{self, Toast},
        workspace_picker,
    },
    layout::{header, sidebar},
    pages::{conversation, settings},
};
use eframe::egui;
use std::time::{Duration, Instant};

impl JanusApp {
    pub(super) fn question_open(&self) -> bool {
        self.page == Page::Chat
            && !self.dialog_open()
            && self
                .state
                .selected
                .is_some_and(|id| self.questions.contains_key(&id))
    }

    pub(super) fn prepare_question(&mut self, context: &egui::Context) {
        if self.question_open() {
            self.questions
                .get_mut(&self.state.selected.unwrap())
                .unwrap()
                .form
                .prepare(context);
        }
    }

    pub(super) fn question_window(&mut self, context: &egui::Context) {
        if !self.question_open() {
            return;
        }
        let id = self.state.selected.unwrap();
        // Keep native controls from the conversation behind the modal surface.
        #[cfg(target_os = "macos")]
        let _ = crate::ui::layout::scroll::take_regions(context);
        let pending = self.questions.get_mut(&id).unwrap();
        let action = question::show(
            context,
            egui::Id::new(("question-sheet", id, pending.request)),
            &mut pending.form,
        );
        match action {
            question::Action::Submit => self.answer_question(id, false),
            question::Action::Skip => self.answer_question(id, true),
            question::Action::None => {}
        }
    }

    pub(super) fn header(&mut self, context: &egui::Context, openness: f32) {
        let action = header::show(context, openness, self.state.sidebar_open);
        if self.question_open() {
            return;
        }
        match action {
            Some(header::Action::ToggleSidebar) => {
                self.state.sidebar_open = !self.state.sidebar_open;
                self.dirty = true;
                context.request_repaint();
            }
            Some(header::Action::NewChat) => self.new_chat(),
            None => {}
        }
    }

    /// The chats whose title, workspace folder or messages hold the search text; none
    /// while it is empty. Only a chat changed since the last search is searched again,
    /// so a search left in the box costs nothing while a reply streams into one chat.
    pub(super) fn search_matches(&mut self) -> Option<std::rc::Rc<[u64]>> {
        use std::hash::{Hash, Hasher};
        let query = self.search.trim();
        if query.is_empty() {
            return None;
        }
        let cache = self.search_cache.get_or_insert_with(Default::default);
        // Typed on, a search is found only in chats that held what it was before, so
        // only those are searched again: going through every message of thousands of
        // chats took a noticeable while for each key.
        let mut narrowed = false;
        if cache.query != query {
            narrowed = !cache.query.is_empty()
                && query
                    .to_ascii_lowercase()
                    .contains(&cache.query.to_ascii_lowercase());
            cache.query = query.to_owned();
            if !narrowed {
                cache.chats.clear();
            }
        }
        let mut chats = std::collections::HashMap::with_capacity(self.state.chats.len());
        let mut matches = Vec::new();
        for chat in &self.state.chats {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            (chat.revision(), &chat.title).hash(&mut hasher);
            let version = hasher.finish();
            let found = match cache.chats.get(&chat.id) {
                Some(&(searched, found)) if searched == version && !(narrowed && found) => found,
                _ => chat.matches(query),
            };
            chats.insert(chat.id, (version, found));
            if found {
                matches.push(chat.id);
            }
        }
        cache.chats = chats;
        if *cache.matches != *matches {
            cache.matches = matches.into();
        }
        Some(cache.matches.clone())
    }

    pub(super) fn sidebar(&mut self, context: &egui::Context, openness: f32) {
        let mut activity: std::collections::HashMap<u64, sidebar::Activity> = self
            .unseen
            .iter()
            .map(|id| (*id, sidebar::Activity::Unseen))
            .collect();
        activity.extend(
            self.active
                .keys()
                .map(|id| (*id, sidebar::Activity::Running)),
        );
        activity.extend(
            self.questions
                .keys()
                .map(|id| (*id, sidebar::Activity::Waiting)),
        );
        let matches = self.search_matches();
        // Picked chats out of sight are let go, as are those the sidebar would change
        // under a question, which takes no input meanwhile.
        if !self.state.sidebar_open {
            self.marked.clear();
        }
        let marked = self.marked.clone();
        let action = sidebar::show(
            context,
            openness,
            sidebar::SidebarState {
                chats: &self.state.chats,
                selected: self.state.selected,
                page: self.page,
                open: self.state.sidebar_open,
                activity: &activity,
                search: &mut self.search,
                matches: matches.as_deref(),
                search_focus: &mut self.search_focus,
                marked: &mut self.marked,
                by_folder: self.state.settings.preferences.chats_by_folder,
            },
        );
        if self.question_open() {
            self.marked = marked;
            return;
        }
        match action {
            Some(sidebar::Action::NewChat) => self.new_chat(),
            Some(sidebar::Action::NewChatIn(folder)) => self.open_folder(&folder),
            Some(sidebar::Action::Settings) => self.open_settings(),
            Some(sidebar::Action::Select(id)) => {
                self.select_chat(id);
                // Opened from a search: show where in the chat the text is.
                let query = self.search.trim();
                let found = self.state.chats.iter().any(|chat| {
                    chat.id == id
                        && !query.is_empty()
                        && chat.messages.iter().any(|message| {
                            crate::ui::content::find::occurrences(&message.content, query)
                                .next()
                                .is_some()
                        })
                });
                if found {
                    self.find = Some(conversation::Find::searching(id, query));
                }
            }
            Some(sidebar::Action::Rename(id, title)) => self.rename = Some((id, title)),
            Some(sidebar::Action::Pin(id, pinned)) => {
                if let Some(chat) = self.state.chats.iter_mut().find(|chat| chat.id == id) {
                    chat.pinned = pinned;
                    chat.touch();
                    self.dirty = true;
                }
            }
            Some(sidebar::Action::CopyMarkdown(id)) => {
                if let Some(chat) = self.state.chats.iter().find(|chat| chat.id == id) {
                    context.copy_text(chat.markdown());
                    self.show_toast(t!("已复制为 Markdown", "Copied as Markdown"), false);
                }
            }
            Some(sidebar::Action::ExportMarkdown(id)) => self.export(id, false),
            Some(sidebar::Action::ExportPage(id)) => self.export(id, true),
            Some(sidebar::Action::ByFolder(on)) => {
                self.state.settings.preferences.chats_by_folder = on;
                self.settings_draft.preferences.chats_by_folder = on;
                self.dirty = true;
            }
            Some(sidebar::Action::Delete(id)) => self.request_delete(id),
            Some(sidebar::Action::DeleteMany(ids)) => self.request_delete_many(ids),
            None => {}
        }
    }

    /// Saves a chat as Markdown where the user chooses.
    /// Saves a chat as Markdown, or as a web page, where the user chooses.
    fn export(&mut self, id: u64, page: bool) {
        let Some(chat) = self.state.chats.iter().find(|chat| chat.id == id) else {
            return;
        };
        let (document, name, title, kind) = if page {
            (
                crate::ui::content::page(chat),
                chat.file_name("html"),
                t!("导出为网页", "Export as web page"),
                (t!("网页", "Web page"), "html"),
            )
        } else {
            (
                chat.markdown(),
                chat.markdown_file_name(),
                t!("导出为 Markdown", "Export as Markdown"),
                ("Markdown", "md"),
            )
        };
        let path = match crate::platform::dialogs::choose_save(title, &name, kind) {
            Ok(Some(path)) => path,
            Ok(None) => return,
            Err(error) => return self.show_toast(error, true),
        };
        match std::fs::write(&path, document) {
            Ok(()) => self.show_toast(t!("对话已导出", "Chat exported"), false),
            Err(error) => self.show_toast(
                tf!("无法写入文件：{error}", "Could not write the file: {error}"),
                true,
            ),
        }
    }

    /// Lists the files of the chat's workspace for `@` on a thread of its own, unless
    /// they were listed in the last few seconds; picks up a list that has come in.
    fn list_workspace_files(&mut self, index: usize, context: &egui::Context) {
        let Some(root) = self.state.chats[index].workspace.clone() else {
            return;
        };
        if let Some(listing) = &mut self.workspace_files {
            if let Some(pending) = &listing.pending {
                match pending.try_recv() {
                    Ok(files) => {
                        listing.files = files;
                        listing.pending = None;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => return,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => listing.pending = None,
                }
            }
            if listing.root == root && listing.listed_at.elapsed() < Duration::from_secs(10) {
                return;
            }
        }
        let (sender, pending) = std::sync::mpsc::channel();
        let (folder, context) = (root.clone(), context.clone());
        std::thread::spawn(move || {
            let files = crate::workspace::Workspace::open(&folder)
                .map(|workspace| workspace.files(5_000))
                .unwrap_or_default();
            let _ = sender.send(files);
            context.request_repaint();
        });
        let files = match self.workspace_files.take() {
            Some(listing) if listing.root == root => listing.files,
            _ => Vec::new(),
        };
        self.workspace_files = Some(WorkspaceFiles {
            root,
            listed_at: Instant::now(),
            files,
            pending: Some(pending),
        });
    }

    pub(super) fn composer(&mut self, ui: &mut egui::Ui) {
        let Some(index) = self.current_index() else {
            return;
        };
        let settings = self.composer_settings(self.state.chats[index].id);
        let models = self.offered_models();
        let dialog_open = self.dialog_open();
        let recent_workspaces = self.recent_workspaces(index);
        let chat = &mut self.state.chats[index];
        let id = chat.id;
        let busy = self.active.contains_key(&id);
        let question_open = self.questions.contains_key(&id);
        let files: &[String] = match (&self.workspace_files, &chat.workspace) {
            (Some(listing), Some(workspace)) if &listing.root == workspace => &listing.files,
            _ => &[],
        };
        let usage = chat
            .context_usage
            .as_ref()
            .filter(|usage| usage.matches(&settings));
        // Replies written again still cost what they did, as Settings → Data counts them.
        let earlier = chat
            .versions
            .values()
            .flat_map(|versions| &versions.others)
            .flat_map(|version| &version.steps);
        let spend = crate::domain::execution::spend(
            chat.traces
                .iter()
                .flat_map(|trace| &trace.steps)
                .chain(earlier),
            |model| self.state.settings.model_price(model),
        )
        .map(|(usage, cost)| crate::ui::components::message::Spend { usage, cost });
        let context = usage.map(|usage| {
            let steps = chat.traces.last().map_or(&[][..], |trace| &trace.steps);
            let last = steps.iter().rfind(|step| step.usage.is_some());
            context_panel::Context {
                usage,
                window: settings.context_window(),
                steps,
                last_cost: last.and_then(|step| {
                    let price = self.state.settings.model_price(step.model.as_deref()?)?;
                    Some(price.cost(&step.usage?))
                }),
                spend,
                sent: (self.tool_sessions.get(&id))
                    .is_some_and(|tools| tools.last_sent().is_some()),
            }
        });
        let action = ui
            .add_enabled_ui(!question_open, |ui| {
                composer::show(
                    ui,
                    composer::Composer {
                        chat: id,
                        text: &mut chat.draft,
                        attachments: &chat.draft_attachments,
                        attaching: if self.links_reading.contains_key(&id) {
                            Some((t!("正在读取网页…", "Reading from the web…"), true))
                        } else if self.attachments_loading.contains(&id) {
                            Some((t!("正在添加附件…", "Adding attachments…"), false))
                        } else {
                            None
                        },
                        workspace: chat.workspace.as_deref(),
                        recent_workspaces: &recent_workspaces,
                        web_search: chat
                            .workspace
                            .is_none()
                            .then_some(self.state.settings.preferences.search_web),
                        read_only: chat
                            .workspace
                            .is_some()
                            .then_some(self.state.settings.preferences.read_only),
                        instructions: &chat.instructions,
                        prompts: &self.state.settings.prompts,
                        command: chat
                            .draft_command
                            .as_ref()
                            .map(|command| command.name.as_str()),
                        files,
                        busy,
                        queued: self.send_after.contains(&id),
                        focus: &mut self.focus_input,
                        can_focus: self.page == Page::Chat && !dialog_open && !question_open,
                        models: model_picker::ModelList {
                            selected: &settings.model,
                            models: &models,
                            loading: self.models_loading,
                            error: self.models_error.as_deref(),
                        },
                        force_model_menu: std::mem::take(&mut self.model_menu_requested),
                        settings: &settings,
                        context,
                    },
                )
            })
            .inner;
        if action.draft_changed {
            chat.touch();
            // Nothing left to send: nothing waits for the reply any more.
            if chat.draft.trim().is_empty()
                && chat.draft_attachments.is_empty()
                && chat.draft_command.is_none()
            {
                self.send_after.remove(&id);
                // Pages read for it go too: the same link sent later is read again.
                self.links_read.remove(&id);
            }
        }
        self.dirty |= action.draft_changed;
        if let Some(position) = action.remove_attachment
            && position < self.state.chats[index].draft_attachments.len()
        {
            self.state.chats[index].draft_attachments.remove(position);
            self.state.chats[index].touch();
            self.dirty = true;
        }
        if action.edit_last
            && !self.active.contains_key(&self.state.chats[index].id)
            && let Some(position) = self.state.chats[index]
                .messages
                .iter()
                .rposition(|message| message.role == crate::domain::Role::User)
        {
            self.edit_message(position);
        }
        if action.attach {
            self.choose_attachments();
        }
        if action.wants_files {
            self.list_workspace_files(index, ui.ctx());
        }
        if action.picked_file {
            self.focus_input = true;
        }
        if let Some(prompt) = action
            .pick_prompt
            .and_then(|position| self.state.settings.prompts.get(position))
        {
            let chat = &mut self.state.chats[index];
            chat.draft_command = Some(prompt.invocation());
            chat.draft.clear();
            chat.touch();
            self.dirty = true;
            self.focus_input = true;
        }
        if action.drop_command {
            self.state.chats[index].draft_command = None;
            self.focus_input = true;
        }
        if action.show_sent
            && let Some(sent) = self
                .tool_sessions
                .get(&id)
                .and_then(|tools| tools.last_sent())
        {
            self.sent_shown = Some(sent_dialog::Sent::new(&sent));
        }
        if action.instructions {
            let chat = &self.state.chats[index];
            self.chat_instructions = Some((chat.id, chat.instructions.clone()));
        }
        if !action.paste_files.is_empty() {
            self.paste_files(action.paste_files);
        }
        if action.paste_image {
            self.paste_image();
        }
        if let Some(text) = action.paste_text {
            self.paste_text(text);
        }
        if action.model.opened
            && !self.models_loading
            && (self.models_error.is_some()
                || self
                    .models_last_attempt
                    .is_none_or(|attempt| attempt.elapsed() >= Duration::from_secs(60)))
        {
            self.refresh_models();
        }
        if let Some(model) = action.model.selected {
            self.choose_model(model);
            self.focus_current_input();
        }
        if let Some(effort) = action.model.reasoning {
            let model = self.state.settings.selected_model().to_owned();
            for service in std::iter::once(&mut self.state.settings.connection)
                .chain(&mut self.state.settings.other_services)
                .chain(std::iter::once(&mut self.settings_draft.connection))
                .chain(&mut self.settings_draft.other_services)
            {
                service.reasoning.insert(model.clone(), effort);
            }
            self.dirty = true;
        }
        match action.workspace {
            Some(workspace_picker::Action::Clear) => {
                self.change_workspace(None);
                ui.ctx().request_repaint();
            }
            Some(workspace_picker::Action::Choose) => {
                self.choose_workspace();
                ui.ctx().request_repaint();
            }
            Some(workspace_picker::Action::Open(path)) => {
                self.change_workspace(Some(&path));
                ui.ctx().request_repaint();
            }
            Some(workspace_picker::Action::Edit(editor)) => self.edit_folder(index, editor),
            Some(workspace_picker::Action::Reveal) => {
                let folder = self
                    .state
                    .chats
                    .get(index)
                    .and_then(|chat| chat.workspace.clone());
                if let Some(Err(error)) =
                    folder.map(|folder| super::settings_data::show_folder(&folder))
                {
                    self.show_toast(error, true);
                }
            }
            None => {}
        }
        if action.stop {
            self.stop(id);
        }
        if action.toggle_web_search {
            let on = !self.state.settings.preferences.search_web;
            self.state.settings.preferences.search_web = on;
            self.settings_draft.preferences.search_web = on;
            self.dirty = true;
        }
        if action.toggle_read_only {
            let on = !self.state.settings.preferences.read_only;
            self.state.settings.preferences.read_only = on;
            self.settings_draft.preferences.read_only = on;
            self.refresh_tool_groups();
            self.dirty = true;
        }
        if action.toggle_queue {
            if !self.send_after.remove(&id) && self.active.contains_key(&id) {
                self.send_after.insert(id);
            }
            self.focus_input = true;
        }
        if action.stop_reading {
            self.stop_reading(id);
        }
        if action.send {
            self.start(self.state.chats[index].draft.clone());
        }
    }

    /// The models on offer. Where there are many to scroll through, as a gateway lists,
    /// the five that answered in chats most recently come first.
    pub(super) fn offered_models(&self) -> Vec<String> {
        let mut models = self.state.settings.model_names();
        if models.len() <= 8 {
            return models;
        }
        let mut latest: std::collections::HashMap<&str, u64> = Default::default();
        for chat in &self.state.chats {
            if let Some(model) = chat.last_model() {
                let at = latest.entry(model).or_insert(chat.updated_at);
                *at = (*at).max(chat.updated_at);
            }
        }
        let mut used: Vec<(u64, &str)> = latest
            .into_iter()
            .filter(|(model, _)| models.iter().any(|offered| offered == model))
            .map(|(model, at)| (at, model))
            .collect();
        used.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
        let recent: Vec<String> = used
            .into_iter()
            .take(5)
            .map(|(_, model)| model.to_owned())
            .collect();
        models.retain(|model| !recent.contains(model));
        recent.into_iter().chain(models).collect()
    }

    /// The folders the other chats work in, most recently used first, at most six; the
    /// chat at `index` has its own folder left out.
    pub(super) fn recent_workspaces(&mut self, index: usize) -> Vec<std::path::PathBuf> {
        let current = self.state.chats[index].workspace.as_deref();
        // This runs on every frame of the chat page, so a history of thousands of
        // workspace chats is gone through once, not once per folder.
        let mut latest: std::collections::HashMap<&std::path::Path, u64> = Default::default();
        for chat in &self.state.chats {
            let Some(workspace) = chat.workspace.as_deref().filter(|w| Some(*w) != current) else {
                continue;
            };
            let at = latest.entry(workspace).or_insert(chat.updated_at);
            *at = (*at).max(chat.updated_at);
        }
        let mut used: Vec<(u64, &std::path::Path)> =
            latest.into_iter().map(|(path, at)| (at, path)).collect();
        used.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
        let used: Vec<&std::path::Path> = used.into_iter().map(|(_, path)| path).collect();
        // Looking a folder up can take seconds on a network share that is gone, so the
        // folders are looked up when the list changes, not in every frame.
        let key = {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            used.hash(&mut hasher);
            hasher.finish()
        };
        if self
            .recent_folders
            .as_ref()
            .is_none_or(|(at, _)| *at != key)
        {
            let found = used
                .into_iter()
                .filter(|path| path.is_dir())
                .take(6)
                .map(std::path::Path::to_path_buf)
                .collect();
            self.recent_folders = Some((key, found));
        }
        self.recent_folders
            .as_ref()
            .map(|(_, found)| found.clone())
            .unwrap_or_default()
    }

    /// Makes `model` the one new requests use, as picking it in the message field does.
    pub(super) fn choose_model(&mut self, model: String) {
        if let Some(id) = self.state.selected {
            self.chat_models.insert(id, model.clone());
        }
        self.state.settings.chat_model = model;
        self.settings_draft
            .chat_model
            .clone_from(&self.state.settings.chat_model);
        self.dirty = true;
    }

    /// Opens the find bar over the selected conversation, or puts the cursor back in it.
    pub(super) fn open_find(&mut self) {
        // An empty chat shows the welcome page, with nothing to find.
        let Some(id) = self
            .current_index()
            .filter(|index| !self.state.chats[*index].messages.is_empty())
            .map(|index| self.state.chats[index].id)
        else {
            return;
        };
        match &mut self.find {
            Some(find) if find.chat == id => find.focus(),
            find => *find = Some(conversation::Find::new(id)),
        }
    }

    pub(super) fn conversation(&mut self, ui: &mut egui::Ui) {
        let Some(index) = self.current_index() else {
            return;
        };
        // Another chat may have been picked in the sidebar since the frame began.
        if self
            .find
            .as_ref()
            .is_some_and(|find| Some(find.chat) != self.state.selected)
        {
            self.find = None;
        }
        let chat = &self.state.chats[index];
        let id = chat.id;
        let terminals = self
            .tool_sessions
            .get(&id)
            .map(|s| s.terminals().snapshots())
            .unwrap_or_default();
        let models = self.offered_models();
        let starting = match self.tool_sessions.get(&id) {
            Some(tools) if self.active.contains_key(&id) => tools.mcp_starting(),
            _ => Vec::new(),
        };
        let mut editing = self.editing.remove(&id);
        let action = ui
            .add_enabled_ui(!self.questions.contains_key(&id), |ui| {
                conversation::show(
                    ui,
                    conversation::Conversation {
                        chat,
                        reply_request: self.active.get(&id).map(|job| job.request),
                        editing: &mut editing,
                        preview: &mut self.pending_preview,
                        terminals: &terminals,
                        find: &mut self.find,
                        models: &models,
                        settings: &self.state.settings,
                        starting: &starting,
                    },
                )
            })
            .inner;
        if let Some(edit) = editing {
            self.editing.insert(id, edit);
        }
        match action {
            conversation::Action::None => return,
            conversation::Action::StopProcess(session) => {
                if let Some(tools) = self.tool_sessions.get(&id)
                    && let Err(error) = tools.terminals().stop(&session)
                {
                    self.show_toast(error, true);
                }
            }
            conversation::Action::Edit(position) => self.edit_message(position),
            conversation::Action::CancelEdit => {
                self.editing.remove(&id);
                self.focus_input = true;
            }
            conversation::Action::SubmitEdit => {
                if let Some((position, content)) = self
                    .editing
                    .get(&id)
                    .map(|edit| (edit.position, edit.content.clone()))
                {
                    let chat = &mut self.state.chats[index];
                    if chat
                        .messages
                        .get(position)
                        .is_some_and(|message| message.role == crate::domain::Role::Assistant)
                    {
                        // A reply is only changed in place; nothing is sent.
                        if self.active.contains_key(&id) {
                            return;
                        }
                        self.dirty |= chat.edit_reply(position, &content);
                        self.editing.remove(&id);
                        self.focus_input = true;
                    } else {
                        self.request_restart(position, content, true, None);
                    }
                }
            }
            conversation::Action::Restart(position, content) => {
                self.request_restart(position, content, false, None)
            }
            // The model is chosen only once the restart goes ahead.
            conversation::Action::RestartWith(position, content, model) => {
                self.request_restart(position, content, false, Some(model))
            }
            conversation::Action::UndoChanges(position) => self.request_undo(id, position),
            conversation::Action::Branch(position) => {
                self.branch_chat(id, position);
            }
            conversation::Action::Continue => self.continue_reply(),
            conversation::Action::ShowReply(position, index) => {
                if let Some(chat) = self.state.chats.iter_mut().find(|chat| chat.id == id)
                    && chat.show_reply(position, index)
                {
                    self.dirty = true;
                }
            }
        }
        ui.ctx().request_repaint();
    }

    pub(super) fn settings_page(&mut self, context: &egui::Context) {
        if std::mem::take(&mut self.services_tab) {
            settings::show_services_tab(context);
        }
        let info = self.data_info(context);
        self.read_skills(context);
        let knowledge = match &self.settings_skills {
            Some(super::settings::Skills::Read(knowledge)) => Some(knowledge),
            _ => None,
        };
        let action = settings::show(
            context,
            &mut self.settings_draft,
            &self.connection_status,
            self.settings_workspace.as_mut(),
            knowledge,
            &info,
            &self.updates.status,
        );
        if action.check_updates {
            self.updates
                .check(context, self.settings_draft.network.clone());
        }
        if action.edited {
            self.settings_edited();
        }
        if action.test_connection {
            self.test_connection();
        }
        if let Some(action) = action.data {
            self.data_action(context, action);
        }
        crate::ui::theme::apply_preferences(context, self.settings_draft.preferences);
    }

    pub(super) fn rename_window(&mut self, context: &egui::Context) {
        let Some((id, mut title)) = self.rename.take() else {
            return;
        };
        match rename_dialog::show(context, id, &mut title) {
            rename_dialog::Action::Save => {
                if let Some(chat) = self.state.chats.iter_mut().find(|chat| chat.id == id) {
                    chat.title = title.trim().into();
                    chat.title_generated = false;
                    chat.touch();
                    self.dirty = true;
                }
            }
            rename_dialog::Action::KeepOpen => self.rename = Some((id, title)),
            rename_dialog::Action::Close => {}
        }
    }

    pub(super) fn chat_instructions_window(&mut self, context: &egui::Context) {
        let Some((id, mut text)) = self.chat_instructions.take() else {
            return;
        };
        // The dialog belongs to the open chat: moving to another one closes it, so
        // its text never lands on a chat the user has left.
        if self.state.selected != Some(id) {
            return;
        }
        // What other chats were asked to be, newest first, to start from.
        let mut chats: Vec<_> = self
            .state
            .chats
            .iter()
            .filter(|chat| chat.id != id && !chat.instructions.trim().is_empty())
            .collect();
        chats.sort_by_key(|chat| std::cmp::Reverse(chat.updated_at));
        let mut others: Vec<String> = Vec::new();
        for chat in chats {
            if others.len() == 10 {
                break;
            }
            if !others.contains(&chat.instructions) {
                others.push(chat.instructions.clone());
            }
        }
        match instructions_dialog::show(context, id, &mut text, &others) {
            instructions_dialog::Action::Save => {
                if let Some(chat) = self.state.chats.iter_mut().find(|chat| chat.id == id) {
                    let text = text.trim();
                    if chat.instructions != text {
                        chat.instructions = text.into();
                        chat.touch();
                        self.dirty = true;
                    }
                }
                self.focus_current_input();
            }
            instructions_dialog::Action::KeepOpen => self.chat_instructions = Some((id, text)),
            instructions_dialog::Action::Close => self.focus_current_input(),
        }
    }

    pub(super) fn sent_window(&mut self, context: &egui::Context) {
        if let Some(sent) = &self.sent_shown
            && !sent_dialog::show(context, sent)
        {
            self.sent_shown = None;
            self.focus_current_input();
        }
    }

    pub(super) fn attachment_preview_window(&mut self, context: &egui::Context) {
        use crate::ui::components::attachment_preview;
        if let Some(attachment) = attachment_preview::requested(context) {
            let window = self.state.settings.context_window() as usize;
            self.attachment_preview = Some(attachment_preview::Preview::new(
                context, attachment, window,
            ));
        }
        if let Some(preview) = &mut self.attachment_preview
            && !attachment_preview::show(context, preview)
        {
            self.attachment_preview = None;
            self.focus_current_input();
        }
    }

    pub(super) fn show_toast(&mut self, message: impl Into<String>, error: bool) {
        self.toast = Some(Toast::new(message, error));
    }

    pub(super) fn toast(&mut self, context: &egui::Context, openness: f32) {
        let without: Vec<(String, String)> = self
            .tool_sessions
            .values()
            .flat_map(|tools| crate::agent::mcp::went_without(&tools.mcp_root()))
            .collect();
        if let Some(message) = went_without(&without) {
            self.show_toast(message, true);
        }
        if let Some(asked) = crate::ui::components::execution_log::take_file_ask(context) {
            self.file_asked(context, asked);
        }
        if let Some(named) = crate::ui::content::file_links::take_opened(context) {
            self.file_named(&named);
        }
        if let Some(posted) = toast::take_posted(context) {
            self.toast = Some(posted);
        }
        let mut lift = 0.;
        if let Some(toast) = &self.toast {
            match toast::show(context, openness, toast) {
                Some(shown) => lift = shown.height() + 8.,
                None => self.toast = None,
            }
        }
        // The notice for a deleted chat has a place of its own, so another toast never
        // takes the chance to undo away; behind a dialog it waits, as the sidebar does.
        let Some(deleted) = &self.deleted else {
            return;
        };
        let remaining = deleted.until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            self.deleted = None;
            return;
        }
        let message = match deleted.chats.as_slice() {
            [(_, chat)] => tf!("已删除“{}”", "Deleted “{}”", chat.title),
            chats => tf!("已删除 {} 个对话", "Deleted {} chats", chats.len()),
        };
        let enabled = !self.dialog_open() && !self.question_open();
        if toast::undo(context, openness, &message, remaining, lift, enabled) {
            self.undo_delete();
        }
    }
}

/// The sidebar's search text, whether each chat held it as it was when searched, and
/// the chats that do.
#[derive(Default)]
pub(super) struct SearchCache {
    query: String,
    chats: std::collections::HashMap<u64, (u64, bool)>,
    matches: std::rc::Rc<[u64]>,
}

/// The files of a workspace that `@` offers in the message field.
pub(super) struct WorkspaceFiles {
    root: std::path::PathBuf,
    listed_at: Instant,
    files: Vec<String>,
    /// A newer list, being made.
    pending: Option<std::sync::mpsc::Receiver<Vec<String>>>,
}

/// What to say of the MCP servers a request went without, by name and why: the model
/// was offered none of their tools.
pub(super) fn went_without(servers: &[(String, String)]) -> Option<String> {
    if let Some((_, why)) = servers.iter().find(|(server, _)| server.is_empty()) {
        let why = why.trim().trim_end_matches(['.', '。']);
        return Some(tf!(
            "这次请求没有用上 MCP 工具：{why}。",
            "This request went without the MCP tools: {why}."
        ));
    }
    // The latest reason for each server, in the order they were first told of.
    let mut latest: Vec<(String, String)> = Vec::new();
    for (server, why) in servers {
        match latest.iter_mut().find(|(name, _)| name == server) {
            Some(told) => told.1.clone_from(why),
            None => latest.push((server.clone(), why.clone())),
        }
    }
    match latest.as_slice() {
        [] => None,
        [(server, why)] => {
            let mut why = why.trim().trim_end_matches(['.', '。']).to_owned();
            if let Some((cut, _)) = why.char_indices().nth(160) {
                why.truncate(cut);
                why.push('…');
            }
            Some(tf!(
                "这次请求没有用上 MCP 服务器 {server}：{why}。可在设置 → 工作区与工具中查看",
                "This request went without the MCP server {server}: {why}. See Settings → Workspace and tools"
            ))
        }
        _ => {
            let names: Vec<&str> = latest.iter().map(|(name, _)| name.as_str()).collect();
            let servers = names.join(t!("、", ", "));
            Some(tf!(
                "这次请求没有用上 MCP 服务器 {servers}，原因见设置 → 工作区与工具",
                "This request went without the MCP servers {servers}; Settings → Workspace and tools says why"
            ))
        }
    }
}
