use super::*;
use crate::{
    domain::{self as state, Chat, Message, Role},
    ui::theme,
};
use eframe::egui::{self, Frame, Margin, Modifiers};
use std::{sync::Arc, time::Duration};

fn app() -> JanusApp {
    let (sender, receiver) = mpsc::channel();
    let mut state = SavedState::default();
    state.settings.base_url = "https://api.example.com/v1".into();
    state.settings.model = "original-model".into();

    state.chats.push(Chat::new(1));
    state.chats[0].draft = "保留的对话草稿".into();
    state.selected = Some(1);
    state.sidebar_open = true;
    JanusApp {
        #[cfg(target_os = "macos")]
        resize_repaint: None,
        #[cfg(target_os = "macos")]
        native_scrollbars: None,
        preview_view: None,

        pending_preview: None,
        settings_draft: state.settings.clone(),
        state,
        store: None,
        receiver,
        emit: Arc::new(move |event| {
            let _ = sender.send(event);
        }),
        active: HashMap::new(),
        tool_sessions: HashMap::new(),
        questions: HashMap::new(),
        next_request: 0,
        next_chat: 2,
        page: Page::Chat,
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
        focus_input: false,
        editing: HashMap::new(),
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
        unreadable: None,
        notice: None,
        crashes: 0,
        window: Default::default(),
        toast: None,
        deleted: None,
        dirty: false,
        last_save: Instant::now(),
        save_failures: 0,
        unsaved_changes: false,
        data_kept: false,
    }
}

fn attach_store(app: &mut JanusApp) -> std::path::PathBuf {
    static NEXT_STORE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let directory = std::env::temp_dir().join(format!(
        "agent-settings-{}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
        NEXT_STORE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    app.store = Some(Store::new(directory.join("state.sqlite3")));
    directory
}

fn chat_frame(
    app: &mut JanusApp,
    context: &egui::Context,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    chat_frame_at_size(app, context, events, egui::vec2(900., 650.))
}

fn chat_frame_at_size(
    app: &mut JanusApp,
    context: &egui::Context,
    events: Vec<egui::Event>,
    size: egui::Vec2,
) -> egui::FullOutput {
    context.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            events,
            time: Some(context.input(|input| input.time) + 1. / 60.),
            ..Default::default()
        },
        |context| {
            app.prepare_question(context);
            app.header(context, 1.);
            app.sidebar(context, 1.);
            egui::TopBottomPanel::bottom("composer-bottom")
                .show_separator_line(false)
                .frame(
                    Frame::NONE
                        .fill(theme::MAIN_FILL)
                        .inner_margin(Margin::symmetric(24, 14)),
                )
                .show(context, |ui| app.composer(ui));
            egui::CentralPanel::default()
                .frame(Frame::NONE.fill(theme::MAIN_FILL))
                .show(context, |ui| app.conversation(ui));
            app.question_window(context);
        },
    )
}

mod appearance;
mod chat;
mod confirmations;
mod find;
mod runtime;

mod interactions;
mod large_history;
mod layout;
mod persistence;
mod routing;
#[cfg(target_os = "macos")]
mod scrolling;
mod settings;
mod streaming;
mod submission;
mod timeline;
mod workspace;
