use super::Page;
use super::{BackgroundRequest, ConnectionStatus, JanusApp};
use crate::{
    domain::{Role, SavedState},
    storage::Store,
    ui::theme,
};
use std::{
    collections::HashMap,
    sync::{Arc, mpsc},
    time::Instant,
};

impl JanusApp {
    pub(crate) fn new(
        cc: &eframe::CreationContext<'_>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        egui_extras::install_image_loaders(&cc.egui_ctx);
        let store = Store::new(Store::default_path());
        let (mut state, store, unreadable, notice) = match store.load() {
            Ok(state) => (state, Some(store), None, None),
            Err(error) => (
                SavedState::default(),
                None,
                Some(store),
                Some(tf!(
                    "历史记录读取失败，本次暂停保存以保护原文件：{error}",
                    "Could not read the history. Saving is paused to protect the original file: {error}"
                )),
            ),
        };
        state.settings.normalize();
        crate::i18n::apply(state.settings.preferences.language);
        state.settings.localize_default_names();
        if state.settings.chat_model.is_empty() {
            state.settings.chat_model = state.settings.model.clone();
        }
        for chat in &mut state.chats {
            chat.finish_steps(
                crate::domain::execution::StepStatus::Stopped,
                t!(
                    "上次执行因应用关闭而中断",
                    "Interrupted when the app was closed"
                ),
            );
            if chat
                .messages
                .last()
                .is_some_and(|m| m.role == Role::Assistant && m.content.is_empty())
                && !chat.traces.iter().any(|trace| {
                    trace.message == chat.messages.len() - 1 && !trace.steps.is_empty()
                })
            {
                chat.messages.pop();
                chat.touch();
            }
        }
        let next_chat = state.chats.iter().map(|c| c.id).max().unwrap_or(0) + 1;
        let next_request = state
            .chats
            .iter()
            .flat_map(|chat| &chat.traces)
            .map(|trace| trace.request)
            .max()
            .unwrap_or(0);
        let (sender, receiver) = mpsc::channel();
        let context = cc.egui_ctx.clone();
        let emit = Arc::new(move |event| {
            let _ = sender.send(event);
            context.request_repaint();
        });
        let settings_draft = state.settings.clone();
        let mut app = Self {
            #[cfg(target_os = "macos")]
            resize_repaint: Some(crate::platform::macos::ResizeRepaint::new(cc)?),
            #[cfg(target_os = "macos")]
            native_scrollbars: Some(crate::platform::macos::NativeScrollbars::new(cc)?),
            #[cfg(target_os = "macos")]
            preview_view: Some(crate::platform::macos::InlinePreview::new(cc)?),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            preview_view: Some(crate::platform::desktop::InlinePreview::new(cc)),
            pending_preview: None,
            state,
            store,
            receiver,
            emit,
            active: HashMap::new(),
            tool_sessions: HashMap::new(),
            questions: HashMap::new(),
            next_request,
            next_chat,
            page: Page::Chat,
            settings_draft,
            settings_changed_at: None,
            settings_workspace: None,
            data_busy: false,
            attachments_loading: Default::default(),
            links_reading: Default::default(),
            links_read: Default::default(),
            send_after: Default::default(),
            models_loading: false,
            models_pending: Default::default(),
            route_cursor: Default::default(),
            models_generation: 0,
            models_error: None,
            models_last_attempt: None,
            model_menu_requested: false,
            connection_status: ConnectionStatus::Idle,
            updates: Default::default(),
            connection_generation: 0,
            local_server: None,
            background_requests: Vec::new(),
            focus_input: true,
            editing: None,
            rename: None,
            chat_instructions: None,
            search: String::new(),
            search_cache: None,
            usage_cache: None,
            workspace_files: None,
            search_focus: None,
            find: None,
            attention: None,
            unseen: Default::default(),
            confirm: None,
            quit_confirmed: false,
            unreadable,
            notice,
            crashes: crate::crash::take_unseen(&crate::crash::directory()),
            window: crate::storage::window::WindowState::load(&janus::paths::data_directory()),
            toast: None,
            dirty: false,
            last_save: Instant::now(),
        };
        if app.current_index().is_none() {
            app.new_chat();
        }
        theme::apply(&cc.egui_ctx);
        theme::apply_preferences(&cc.egui_ctx, app.state.settings.preferences);
        app.refresh_models();
        if app.needs_service() {
            app.background_requests
                .push(BackgroundRequest::LocalServers);
        }
        let preferences = app.state.settings.preferences;
        if preferences.check_updates {
            app.updates.check_on_start(
                &cc.egui_ctx,
                app.state.settings.network.clone(),
                preferences.skipped_update,
            );
        }
        Ok(app)
    }
}
