use super::Page;
use super::{BackgroundRequest, ConnectionStatus, JanusApp};
use crate::{domain::SavedState, storage::Store, ui::theme};
use std::{
    collections::HashMap,
    sync::{Arc, mpsc},
    time::Instant,
};

impl JanusApp {
    pub(crate) fn new(
        cc: &eframe::CreationContext<'_>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        crate::ui::pictures::install(&cc.egui_ctx);
        let store = Store::new(Store::default_path());
        let mut data_kept = false;
        let (mut state, store, unreadable, notice) = match store.load() {
            Ok(state) => (state, Some(store), None, None),
            Err(error) => {
                // Only a damaged file is offered to be set aside: one from a newer Janus
                // waits for an upgrade, and one held by another program or that cannot
                // be opened now is read again on the next start.
                data_kept = error.kind() != std::io::ErrorKind::Other;
                let notice = match error.kind() {
                    std::io::ErrorKind::Other | std::io::ErrorKind::Unsupported => tf!(
                        "历史记录读取失败，本次暂停保存以保护原文件：{error}",
                        "Could not read the history. Saving is paused to protect the original file: {error}"
                    ),
                    _ => tf!(
                        "历史记录暂时打不开（可能被别的程序占用，或没有读写权限），本次暂停保存。关闭占用它的程序或修好权限后，重新打开 Janus：{error}",
                        "The history can't be opened right now (another program may be using it, or it can't be read or written). Saving is paused. Close that program or fix the permissions, then reopen Janus: {error}"
                    ),
                };
                (SavedState::default(), None, Some(store), Some(notice))
            }
        };
        if let Some(store) = &store {
            store.back_up();
            // Snapshots of workspaces not used for a while take room for nothing, as do
            // the outputs of chats deleted since.
            let folders = store.snapshot_folders();
            let outputs = store.output_folders();
            let chats: Vec<u64> = state.chats.iter().map(|chat| chat.id).collect();
            std::thread::spawn(move || {
                // First: a chat begun from now on is not among `chats`.
                crate::workspace::outputs::prune(&outputs, &chats);
                crate::workspace::snapshots::prune(&folders);
                crate::workspace::tools::kept::prune();
            });
        }
        state.settings.normalize();
        crate::i18n::apply(state.settings.preferences.language);
        state.settings.localize_default_names();
        if state.settings.chat_model.is_empty() {
            state.settings.chat_model = state.settings.model.clone();
        }
        for chat in &mut state.chats {
            chat.mend();
            chat.recover_after_close();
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
        crate::ui::pictures::use_network(&state.settings.network);
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        crate::platform::dialogs::open_over(cc);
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
            settings_skills: None,
            data_busy: false,
            attachments_loading: Default::default(),
            attachment_loads: Default::default(),
            waiting_inputs: Default::default(),
            links_reading: Default::default(),
            recent_folders: None,
            links_read: Default::default(),
            send_after: Default::default(),
            after_stop: Default::default(),
            chat_models: Default::default(),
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
            environment_key: None,
            background_requests: Vec::new(),
            focus_input: true,
            editing: Default::default(),
            rename: None,
            chat_instructions: None,
            sent_shown: None,
            attachment_preview: None,
            search: String::new(),
            search_cache: None,
            usage_cache: None,
            workspace_files: None,
            search_focus: None,
            marked: Vec::new(),
            find: None,
            attention: None,
            unseen: Default::default(),
            confirm: None,
            folders: None,
            quit_confirmed: false,
            services_tab: false,
            unreadable,
            data_kept,
            notice,
            crashes: crate::crash::take_unseen(&crate::crash::directory()),
            window: crate::storage::window::WindowState::load(&janus::paths::data_directory()),
            toast: None,
            deleted: None,
            dirty: false,
            last_save: Instant::now(),
            save_failures: 0,
            unsaved_changes: false,
        };
        if app.current_index().is_none() {
            app.new_chat();
        }
        let unsaved = super::persistence::unsaved_at_quit(&app.data_folder());
        if let Some(said) = super::persistence::unsaved_notice(&unsaved) {
            app.notice = Some(match app.notice.take() {
                Some(notice) => format!("{notice}\n\n{said}"),
                None => said,
            });
        }
        theme::apply(&cc.egui_ctx);
        theme::apply_preferences(&cc.egui_ctx, app.state.settings.preferences);
        // The size the interface was zoomed to last time (Cmd or Ctrl with + and −).
        cc.egui_ctx.set_zoom_factor(app.window.zoom);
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
