use super::Page;
use super::{BackgroundRequest, ConnectionStatus, JanusApp};
use crate::{
    agent, inference,
    workspace::{Workspace, knowledge::Knowledge},
};
use eframe::egui;
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

pub(super) const SETTINGS_SAVE_DELAY: Duration = Duration::from_millis(500);

/// The skills for the settings page, once they have been read.
pub(super) enum Skills {
    Reading(mpsc::Receiver<Knowledge>),
    Read(Knowledge),
}

impl JanusApp {
    pub(super) fn open_settings(&mut self) {
        if self.page == Page::Settings {
            return;
        }
        self.close_preferences();
        self.reset_connection_test();
        self.settings_draft = self.state.settings.clone();
        let workspace = self
            .current_index()
            .and_then(|index| self.state.chats[index].workspace.as_deref())
            .and_then(|path| crate::workspace::Workspace::open(path).ok())
            .map(|workspace| {
                let result = workspace.read_instructions();
                let error = result.as_ref().err().cloned();
                let text = result.unwrap_or_default();
                crate::ui::pages::settings::WorkspaceInstructions {
                    workspace,
                    saved: text.clone(),
                    text,
                    error,
                }
            });
        if !self.settings_workspace.as_ref().is_some_and(|old| {
            old.text != old.saved
                && workspace
                    .as_ref()
                    .is_some_and(|new| new.workspace.root == old.workspace.root)
        }) {
            self.settings_workspace = workspace;
        }
        self.settings_skills = None;
        self.page = Page::Settings;
        self.focus_input = false;
        self.model_menu_requested = false;
    }

    /// Reads the skills of the chat's workspace and the user's own on a thread of its own,
    /// once the settings page shows them; what the chat came upon since is told as well.
    pub(super) fn read_skills(&mut self, context: &egui::Context) {
        match &self.settings_skills {
            None if crate::ui::pages::settings::showing_workspace(context) => {}
            None | Some(Skills::Read(_)) => return,
            Some(Skills::Reading(pending)) => {
                match pending.try_recv() {
                    Ok(read) => self.settings_skills = Some(Skills::Read(read)),
                    Err(mpsc::TryRecvError::Empty) => {}
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.settings_skills = Some(Skills::Read(Knowledge::default()));
                    }
                }
                return;
            }
        }
        let chat = self.current_index().map(|index| &self.state.chats[index]);
        let folder = chat.and_then(|chat| chat.workspace.clone());
        let session = chat.and_then(|chat| self.tool_sessions.get(&chat.id));
        let told = session.map(|session| session.knowledge_warnings());
        let (sender, pending) = mpsc::channel();
        let context = context.clone();
        std::thread::spawn(move || {
            let workspace = folder.and_then(|folder| Workspace::open(&folder).ok());
            let mut knowledge = Knowledge::catalog(workspace.as_ref());
            knowledge.warn_all(told.unwrap_or_default());
            let _ = sender.send(knowledge);
            context.request_repaint();
        });
        self.settings_skills = Some(Skills::Reading(pending));
    }

    /// Settings at Model services, whichever tab was open last.
    pub(super) fn open_service_settings(&mut self) {
        self.open_settings();
        self.services_tab = true;
    }

    /// The settings of a new service of `provider`, ready for its key to be pasted.
    pub(super) fn add_service_of(
        &mut self,
        context: &egui::Context,
        provider: crate::domain::settings::Provider,
    ) {
        self.open_service_settings();
        let draft = &mut self.settings_draft;
        // One of the provider's that still lacks its key is gone on with, and a service
        // nothing was entered for yet becomes it.
        let begun = draft
            .services()
            .find(|service| service.provider == provider && service.api_key.trim().is_empty())
            .map(|service| service.id);
        if let Some(id) = begun {
            draft.switch_service(id);
        } else if draft.connection.configured() {
            draft.add_service();
        }
        let previous = std::mem::replace(&mut draft.provider, provider);
        if previous != provider || draft.base_url.trim().is_empty() {
            draft.connection.provider_changed(previous);
        }
        draft.name = provider.label().into();
        draft.enabled = true;
        self.settings_changed_at = Some(Instant::now());
        crate::ui::pages::settings::focus_service_key(context);
    }

    pub(super) fn close_preferences(&mut self) {
        if self.page == Page::Chat {
            return;
        }
        self.save_settings();
        self.page = Page::Chat;
        self.settings_draft.api_key.clear();
        self.reset_connection_test();
        self.focus_current_input();
    }

    pub(super) fn reset_connection_test(&mut self) {
        self.connection_generation += 1;
        self.connection_status = ConnectionStatus::Idle;
        self.background_requests
            .retain(|request| !matches!(request, BackgroundRequest::ConnectionTest { .. }));
    }

    pub(super) fn test_connection(&mut self) {
        self.save_settings();
        self.reset_connection_test();
        if let Err(error) = inference::endpoint(&self.settings_draft.base_url, "models") {
            self.connection_status = ConnectionStatus::Failed(error);
            return;
        }
        self.connection_status = ConnectionStatus::Testing;
        let mut settings = self.settings_draft.clone();
        settings.api_key = crate::domain::settings::clean_key(&settings.api_key);
        self.background_requests
            .push(BackgroundRequest::ConnectionTest {
                settings,
                generation: self.connection_generation,
            });
    }

    pub(super) fn dispatch_background_requests(&mut self) {
        for request in self.background_requests.drain(..) {
            match request {
                BackgroundRequest::Models {
                    settings,
                    generation,
                } => agent::spawn_models(settings, generation, self.emit.clone()),
                BackgroundRequest::ConnectionTest {
                    settings,
                    generation,
                } => agent::spawn_connection_test(settings, generation, self.emit.clone()),
                BackgroundRequest::LocalServers => agent::spawn_local_servers(self.emit.clone()),
                BackgroundRequest::Title {
                    settings,
                    chat,
                    expected,
                    exchange,
                } => agent::spawn_title(settings, chat, expected, exchange, self.emit.clone()),
            }
        }
    }

    pub(super) fn needs_service(&self) -> bool {
        let settings = &self.state.settings;
        !settings
            .services()
            .any(|service| settings.service_available(service) && !service.lacks_key())
    }

    /// Sets up the local model server the first start found, in the empty service if
    /// there is one, and loads its models.
    pub(super) fn use_local_server(&mut self, server: crate::domain::settings::LocalServer) {
        self.use_preset(
            server.provider(),
            server.base_url(),
            server.label(),
            server.protocol(),
        );
    }

    /// Sets up the provider whose key the first start found in the environment, where
    /// the key stays: the service is saved without one and reads it from there.
    pub(super) fn use_environment_key(&mut self, provider: crate::domain::settings::Provider) {
        self.use_preset(
            provider,
            provider.base_url(),
            provider.label(),
            crate::domain::settings::ApiProtocol::Auto,
        );
    }

    fn use_preset(
        &mut self,
        provider: crate::domain::settings::Provider,
        base_url: &str,
        name: &str,
        protocol: crate::domain::settings::ApiProtocol,
    ) {
        let mut draft = self.state.settings.clone();
        // One set up before and turned off is turned back on, not added twice; one with
        // a key of its own is left as it is.
        let earlier = draft
            .services()
            .find(|service| {
                service.provider == provider
                    && service.base_url.trim_end_matches('/') == base_url
                    && service.api_key.trim().is_empty()
            })
            .map(|service| service.id);
        if let Some(id) = earlier {
            draft.switch_service(id);
        } else if draft.connection.configured() {
            draft.add_service();
        }
        draft.provider = provider;
        draft.base_url = base_url.into();
        draft.name = name.into();
        draft.api_key.clear();
        draft.protocol = protocol;
        draft.enabled = true;
        draft.connection.clear_models();
        self.settings_draft = draft;
        // The model picked before belongs to a service that is off; take one of this one's.
        self.state.settings.chat_model.clear();
        self.settings_changed_at = Some(Instant::now());
        self.save_settings();
        self.local_server = None;
        self.environment_key = None;
    }

    pub(super) fn settings_edited(&mut self) {
        self.reset_connection_test();
        self.settings_changed_at = Some(Instant::now());
        self.toast = None;
    }

    pub(super) fn autosave_settings(&mut self, context: &egui::Context) {
        if let Some(changed_at) = self.settings_changed_at {
            let remaining = SETTINGS_SAVE_DELAY.saturating_sub(changed_at.elapsed());
            if remaining.is_zero() {
                self.save_settings();
            } else {
                context.request_repaint_after(remaining);
            }
        }
    }

    /// Switches off, for each chat's tools, the groups the settings switch off and, in a
    /// read-only workspace chat, those that change things, and sets what is asked before
    /// it runs and whether commands reach the network. A running request's tools look
    /// them up at every call, so a change applies to it at once; turning commands or
    /// their network off stops the processes still running.
    pub(super) fn refresh_tool_groups(&self) {
        let settings = &self.state.settings;
        for (id, session) in &self.tool_sessions {
            let mut groups = settings.disabled_tool_groups.clone();
            let workspace = self
                .state
                .chats
                .iter()
                .any(|chat| chat.id == *id && chat.workspace.is_some());
            if workspace && settings.preferences.read_only {
                groups.extend(
                    crate::domain::settings::READ_ONLY_GROUPS
                        .iter()
                        .map(|group| group.to_string()),
                );
            }
            session.set_disabled(&groups);
            session.set_approval(settings.approval);
            session.set_network(&settings.network);
        }
    }

    pub(super) fn save_settings(&mut self) {
        self.store_settings(false);
    }

    /// Saves the draft. Each service's models and reasoning, which the app keeps current
    /// while the draft waits, carry over to it, unless the draft was read from a file:
    /// its services' are what the user brought, however their ids match these.
    pub(super) fn store_settings(&mut self, imported: bool) {
        if self.settings_changed_at.take().is_none() {
            return;
        }
        let workspace_changed = self
            .settings_workspace
            .as_ref()
            .is_some_and(|w| w.text != w.saved);
        let mut workspace_error = None;
        if workspace_changed {
            let workspace = self.settings_workspace.as_mut().unwrap();
            match workspace.workspace.write_instructions(&workspace.text) {
                Ok(()) => {
                    workspace.saved.clone_from(&workspace.text);
                    workspace.error = None;
                }
                Err(error) => {
                    workspace.error = Some(error.clone());
                    workspace_error = Some(error);
                }
            }
        }
        let mut next = self.settings_draft.clone();
        next.chat_model.clone_from(&self.state.settings.chat_model);
        next.normalize();
        for service in std::iter::once(&mut next.connection)
            .chain(&mut next.other_services)
            .filter(|_| !imported)
        {
            if let Some(previous) = self
                .state
                .settings
                .services()
                .find(|previous| previous.id == service.id)
            {
                if service.base_url != previous.base_url
                    || service.api_key != previous.api_key
                    || service.headers != previous.headers
                    || service.custom_models != previous.custom_models
                    || service.provider != previous.provider
                    || service.protocol != previous.protocol
                {
                    service.clear_models();
                } else {
                    service.model.clone_from(&previous.model);
                    service.known_models.clone_from(&previous.known_models);
                    service.model_contexts.clone_from(&previous.model_contexts);
                    service.model_contexts_updated_at = previous.model_contexts_updated_at;
                    service.reasoning.clone_from(&previous.reasoning);
                    service
                        .reasoning_profiles
                        .clone_from(&previous.reasoning_profiles);
                }
            }
        }
        // Showing, adding or removing another service in Settings leaves the model chats
        // use as it was, though it was never picked by hand.
        if next.chat_model.is_empty() {
            let previous = self.state.settings.selected_model();
            if next.model_names().iter().any(|model| model == previous) {
                next.chat_model = previous.to_owned();
            }
        }
        let discovery_changed = next.services().count() != self.state.settings.services().count()
            || next.services().any(|service| {
                self.state
                    .settings
                    .services()
                    .find(|old| old.id == service.id)
                    .is_none_or(|old| {
                        old.base_url != service.base_url
                            || old.api_key != service.api_key
                            || old.headers != service.headers
                            || old.custom_models != service.custom_models
                            || old.enabled != service.enabled
                            || old.provider != service.provider
                            || old.protocol != service.protocol
                            || old.auto_context_window != service.auto_context_window
                    })
            })
            || next.network != self.state.settings.network;
        if next != self.state.settings {
            if next.mcp_servers != self.state.settings.mcp_servers {
                crate::agent::mcp::retain(&next.mcp_servers);
            }
            let typed = std::mem::replace(&mut self.settings_draft, next.clone());
            // The address and key fields keep what is being typed in them, such as the
            // slash of `https://` or of `…/` before `v1`: saved, they are trimmed, which
            // changes nothing in what is sent.
            for service in std::iter::once(&mut self.settings_draft.connection)
                .chain(&mut self.settings_draft.other_services)
            {
                if let Some(typed) = typed.services().find(|typed| typed.id == service.id) {
                    service.base_url.clone_from(&typed.base_url);
                    service.api_key.clone_from(&typed.api_key);
                }
            }
            crate::ui::pictures::use_network(&next.network);
            self.state.settings = next;
            self.refresh_tool_groups();
            if discovery_changed {
                self.invalidate_models();
            }
            self.dirty = true;
            match self.save_state() {
                Ok(()) => {
                    self.show_toast(t!("设置已自动保存", "Settings saved automatically"), false)
                }
                Err(error) => self.show_toast(error, true),
            }
            if discovery_changed {
                self.refresh_models();
            }
        } else if workspace_changed && workspace_error.is_none() {
            self.show_toast(
                t!(
                    "工作区指令已自动保存",
                    "Workspace instructions saved automatically"
                ),
                false,
            );
        }
        if let Some(error) = workspace_error {
            self.show_toast(error, true);
        }
    }

    fn invalidate_models(&mut self) {
        self.models_generation += 1;
        self.models_loading = false;
        self.models_pending.clear();
        self.models_error = None;
        self.models_last_attempt = None;
        self.background_requests
            .retain(|r| !matches!(r, BackgroundRequest::Models { .. }));
    }
}
