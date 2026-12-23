mod attachments;
mod chat;
mod confirm;

mod events;
mod interactions;
mod lifecycle;
mod links;
mod models;
mod navigation;
mod persistence;
mod routing;
mod settings;
mod settings_data;
mod startup;
mod updates;
mod view;
mod workspace;

use crate::ui::pages::Page;
use crate::{
    agent::{Emit, Event},
    domain::{SavedState, Settings},
    storage::Store,
    ui::{
        components::{message_editor::MessageEdit, toast::Toast},
        pages::settings::ConnectionStatus,
    },
};
use std::{collections::HashMap, sync::mpsc, time::Instant};
use tokio::sync::oneshot;

struct Active {
    request: u64,
    cancel: oneshot::Sender<()>,
    /// The service and model the request went to, for follow-up work on its reply.
    route: Option<Settings>,
}

impl Active {
    fn reply(request: u64, cancel: oneshot::Sender<()>) -> Self {
        Self {
            request,
            cancel,
            route: None,
        }
    }

    fn routed(mut self, settings: Settings) -> Self {
        self.route = Some(settings);
        self
    }
}

enum BackgroundRequest {
    Models {
        settings: Settings,
        generation: u64,
    },
    ConnectionTest {
        settings: Settings,
        generation: u64,
    },
    LocalServers,
    Title {
        settings: Settings,
        chat: u64,
        expected: String,
        exchange: (String, String),
    },
}

pub(crate) struct JanusApp {
    #[cfg(target_os = "macos")]
    resize_repaint: Option<crate::platform::macos::ResizeRepaint>,
    #[cfg(target_os = "macos")]
    native_scrollbars: Option<crate::platform::macos::NativeScrollbars>,
    #[cfg(target_os = "macos")]
    preview_view: Option<crate::platform::macos::InlinePreview>,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    preview_view: Option<crate::platform::desktop::InlinePreview>,
    pending_preview: Option<crate::ui::content::PreviewRequest>,
    state: SavedState,
    store: Option<Store>,
    receiver: mpsc::Receiver<Event>,
    emit: Emit,
    active: HashMap<u64, Active>,
    tool_sessions: HashMap<u64, crate::agent::SessionTools>,
    questions: HashMap<u64, interactions::PendingQuestion>,
    next_request: u64,
    next_chat: u64,
    page: Page,
    settings_draft: Settings,
    settings_changed_at: Option<Instant>,
    settings_workspace: Option<crate::ui::pages::settings::WorkspaceInstructions>,
    /// The skills the settings page lists, from when it first shows them.
    settings_skills: Option<settings::Skills>,
    data_busy: bool,
    attachments_loading: std::collections::HashSet<u64>,
    /// The file load each chat waits for: one begun before the chat was deleted and
    /// brought back must not end the wait for a later one.
    attachment_loads: HashMap<u64, u64>,
    /// Files dropped or pasted in a chat while it was reading others, by chat.
    waiting_inputs: std::collections::HashMap<u64, Vec<attachments::Input>>,
    /// Chats whose message waits for the pages it links to, with the message as sent
    /// and what is being read for it: its links, and its search.
    links_reading: HashMap<u64, (String, Vec<String>)>,
    /// The links already read for each chat's next message.
    links_read: HashMap<u64, Vec<String>>,
    /// The folders other chats used that the workspace button offers, with a hash of
    /// the list they were found in.
    recent_folders: Option<(u64, Vec<std::path::PathBuf>)>,
    /// Chats whose draft is sent as soon as the reply being written finishes.
    send_after: std::collections::HashSet<u64>,
    /// What waits in a chat for the reply it stopped, by its request, to have ended:
    /// files are put back only once the reply's last command can write no more.
    after_stop: HashMap<u64, (u64, confirm::Pending)>,
    /// The model picked in each chat this session, which it goes back to when opened
    /// again, before anything was sent with it.
    chat_models: std::collections::HashMap<u64, String>,
    models_loading: bool,
    models_pending: std::collections::HashSet<u64>,
    route_cursor: HashMap<String, u64>,
    models_generation: u64,
    models_error: Option<String>,
    models_last_attempt: Option<Instant>,
    model_menu_requested: bool,
    connection_status: ConnectionStatus,
    updates: updates::State,
    connection_generation: u64,
    /// How many models a local Ollama offered while no service could be used.
    local_server: Option<(crate::domain::settings::LocalServer, usize)>,
    /// A preset provider whose key an environment variable held while no service could
    /// be used, and the variable.
    environment_key: Option<(crate::domain::settings::Provider, &'static str)>,
    background_requests: Vec<BackgroundRequest>,
    focus_input: bool,
    /// The message being edited in each chat, which waits there while another is shown.
    editing: HashMap<u64, MessageEdit>,
    /// A chat's instructions being edited, as typed so far.
    chat_instructions: Option<(u64, String)>,
    /// What the last model call of a chat was sent, while it is looked at.
    sent_shown: Option<crate::ui::components::sent_dialog::Sent>,
    /// The attachment shown over the window, after a click on its card.
    attachment_preview: Option<crate::ui::components::attachment_preview::Preview>,
    rename: Option<(u64, String)>,
    /// What the sidebar searches the chats for, and the chats that last matched it.
    search: String,
    search_cache: Option<view::SearchCache>,
    /// Usage month by month for Settings → Data, and what it was worked out from.
    usage_cache: Option<(u64, Vec<crate::domain::execution::MonthSpend>)>,
    /// The files of a workspace that `@` offers in the message field, and when they were listed.
    workspace_files: Option<view::WorkspaceFiles>,
    /// The search field, while it has keyboard focus.
    search_focus: Option<eframe::egui::Id>,
    /// The chats picked in the sidebar to delete together.
    marked: Vec<u64>,
    /// The find bar over the selected conversation, while it is open.
    find: Option<crate::ui::pages::conversation::Find>,
    /// What to ask of the window manager once the frame runs, if Janus is in the background.
    attention: Option<eframe::egui::UserAttentionType>,
    /// Chats whose reply finished while they were not in view, until they are opened.
    unseen: std::collections::HashSet<u64>,
    confirm: Option<confirm::Pending>,
    /// Folders that later launches, as `janus <folder>`, ask this one to open.
    folders: Option<crate::platform::open_folder::Inbox>,
    /// The user said to quit even though replies were being written.
    quit_confirmed: bool,
    /// Settings open next on Model services, as for a first service to add.
    services_tab: bool,
    /// The store whose database could not be read at startup, kept until the user
    /// sets it aside; nothing is saved meanwhile, so the original file stays intact.
    unreadable: Option<Store>,
    /// The history could not be read for a reason other than damage (saved by a newer
    /// Janus, held by another program, no permission): it waits rather than being set aside.
    data_kept: bool,
    notice: Option<String>,
    /// Crash reports written since the last start, pointed out until dismissed.
    crashes: usize,
    /// The window's size and state, saved on exit for the next start.
    window: crate::storage::window::WindowState,
    toast: Option<Toast>,
    /// The chats deleted last, while the notice offering to undo it is up.
    deleted: Option<navigation::Deleted>,
    dirty: bool,
    last_save: Instant,
    /// Background saves that failed in a row; later tries wait longer.
    save_failures: u32,
    /// Changes made while there was nowhere to save them, as when the history could not
    /// be read: quitting loses them, so it asks first.
    unsaved_changes: bool,
}

#[cfg(test)]
mod tests;
