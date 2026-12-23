use super::JanusApp;
use super::Page;
use crate::ui::{pages::welcome, theme};
use eframe::egui::{self, Frame, Key, Margin, Modifiers};
use std::time::Duration;

impl JanusApp {
    /// Escape closes the innermost thing open: a dialog, the chat search, a popup, the
    /// composer's list of prompts or files, the find bar, the settings page, a message
    /// being edited, and last the running request of the selected chat.
    pub(super) fn escape(&mut self, context: &egui::Context) {
        if !context.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            return;
        }
        if self.confirm.is_some() {
            self.dismiss_confirm();
        } else if let Some(field) = self.search_focus.take() {
            self.search.clear();
            context.memory_mut(|memory| memory.surrender_focus(field));
        } else if self.rename.is_some() {
            self.rename = None;
        } else if self.chat_instructions.take().is_some() {
            self.focus_input = true;
        } else if self.attachment_preview.take().is_some() || self.sent_shown.take().is_some() {
            self.focus_current_input();
        } else if context.memory(|memory| memory.any_popup_open()) {
            context.memory_mut(|memory| memory.close_popup());
        } else if self.page == Page::Chat
            && context.data(|data| {
                data.get_temp::<bool>(crate::ui::components::composer::suggestions_id())
                    .unwrap_or(false)
            })
        {
            crate::ui::components::composer::dismiss_suggestions(context);
        } else if self.page == Page::Chat && self.find.take().is_some() {
            self.focus_input = true;
        } else if !self.marked.is_empty() {
            self.marked.clear();
        } else if self.page != Page::Chat {
            self.close_preferences();
        } else if let Some(id) = self
            .state
            .selected
            .filter(|id| self.editing.contains_key(id))
        {
            self.editing.remove(&id);
            self.focus_input = true;
        } else if let Some(id) = self
            .state
            .selected
            .filter(|id| self.active.contains_key(id))
        {
            // Only a running request is stopped: an idle chat's background
            // processes, such as a dev server, are meant to outlive its replies.
            self.stop(id);
        } else if let Some(id) = self.state.selected {
            self.stop_reading(id);
        }
    }

    pub(super) fn sync_preview(&mut self, context: &egui::Context) {
        let request = self.pending_preview.take();
        let unobstructed = !self.dialog_open()
            && !self
                .state
                .selected
                .is_some_and(|id| self.questions.contains_key(&id))
            && !context.memory(|memory| memory.any_popup_open());
        if let Some(preview) = &mut self.preview_view {
            preview.sync(request.as_ref().filter(|_| unobstructed), context);
        }
    }
}

impl eframe::App for JanusApp {
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }

    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        self.draw(context);
    }

    fn raw_input_hook(&mut self, context: &egui::Context, input: &mut egui::RawInput) {
        crate::ui::input_method::hold_window_input_method_keys(context, input);
    }

    fn on_exit(&mut self, #[cfg(not(target_os = "windows"))] _gl: Option<&eframe::glow::Context>) {
        self.settle_before_quit();
        self.questions.clear();
        for tools in self.tool_sessions.values() {
            tools.shutdown();
        }
        crate::agent::mcp::shutdown();
        self.save_settings();
        let _ = self.window.save(&janus::paths::data_directory());
        for (_, job) in self.active.drain() {
            let _ = job.cancel.send(());
        }
        let folder = self.data_folder();
        if let Some(path) = self.save_before_quit(&folder) {
            eprintln!("janus: the chats were kept in {}", path.display());
        }
    }
}

impl JanusApp {
    /// Takes in what replies sent since the last frame, as the end of a reply or a tool
    /// step that changed files, so it is saved; a message queued behind a reply stays in
    /// its field rather than go out as Janus quits.
    pub(super) fn settle_before_quit(&mut self) {
        self.send_after.clear();
        // Nor is an exchange written again for a reply stopped just now.
        self.after_stop.clear();
        self.events();
    }

    /// One frame of the whole window.
    pub(super) fn draw(&mut self, context: &egui::Context) {
        self.open_asked_folders(context);
        #[cfg(target_os = "macos")]
        if let Some(resize) = &self.resize_repaint {
            resize.repaint(context);
        }
        theme::apply_preferences(
            context,
            if self.page != Page::Chat {
                self.settings_draft.preferences
            } else {
                self.state.settings.preferences
            },
        );
        #[cfg(target_os = "macos")]
        if let Some(scrollbars) = &self.native_scrollbars {
            scrollbars.begin_frame(context);
        }
        let zoom = context.zoom_factor();
        context.input(|input| {
            // The size the system gave, not egui's stand-in before it has one.
            let screen = input
                .raw
                .screen_rect
                .map_or(egui::Vec2::ZERO, |rect| rect.size());
            self.window.follow(input.viewport(), screen, zoom)
        });
        let previous_page = self.page;
        self.events();
        if context.input(|input| input.viewport().close_requested()) {
            self.close_requested(context);
        }
        if self.page == Page::Chat
            && let Some(id) = self.state.selected
        {
            self.unseen.remove(&id);
        }
        if let Some(kind) = self.attention.take() {
            // The system stops asking once the window comes to the front.
            if !context.input(|input| input.viewport().focused.unwrap_or(true)) {
                context.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(kind));
            }
        }
        self.dropped_attachments(context);
        self.prepare_question(context);
        let question_open = self.question_open();
        // Shortcuts wait while a dialog is open: switching chats would close it and
        // lose what was typed in it.
        let blocked = question_open || self.dialog_open();
        // Checked first: Command-N alone also matches with Shift held.
        if !blocked
            && context.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::N))
        {
            self.new_chat_beside();
        }
        if !blocked && context.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::N)) {
            self.new_chat();
        }
        if !blocked && context.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Comma)) {
            self.open_settings();
        }
        if !blocked && context.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Backslash)) {
            self.state.sidebar_open = !self.state.sidebar_open;
            self.dirty = true;
        }
        if !blocked {
            // Cmd+1 … Cmd+9 open the chats in the order the sidebar lists them.
            const DIGITS: [Key; 9] = [
                Key::Num1,
                Key::Num2,
                Key::Num3,
                Key::Num4,
                Key::Num5,
                Key::Num6,
                Key::Num7,
                Key::Num8,
                Key::Num9,
            ];
            if let Some(place) = DIGITS
                .iter()
                .position(|key| context.input_mut(|i| i.consume_key(Modifiers::COMMAND, *key)))
                && let Some(&id) = self.listed().get(place)
            {
                self.select_chat(id);
            }
            // Ctrl+Tab and Ctrl+Shift+Tab go to the next and the previous chat, as tabs
            // in a browser. Shift first: the shorter pattern matches with it held too.
            let back =
                context.input_mut(|i| i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab));
            if back || context.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Tab)) {
                self.step_chat(if back { -1 } else { 1 });
            }
        }
        if !blocked
            && self.page == Page::Chat
            && context.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F))
        {
            self.open_find();
        }
        if !blocked
            && context
                .input_mut(|i| i.consume_shortcut(&crate::ui::layout::sidebar::SEARCH_SHORTCUT))
        {
            if !self.state.sidebar_open {
                self.state.sidebar_open = true;
                self.dirty = true;
            }
            context.data_mut(|data| {
                data.insert_temp(
                    egui::Id::new(crate::ui::layout::sidebar::FOCUS_SEARCH),
                    true,
                )
            });
        }
        // The find bar belongs to the chat it was opened on: another chat, such as a new
        // one showing the welcome page, has none for Escape to close. Away from the chat
        // page, nothing is marked as found.
        if self
            .find
            .as_ref()
            .is_some_and(|find| Some(find.chat) != self.state.selected)
        {
            self.find = None;
        }
        if self.find.is_none() || self.page != Page::Chat {
            crate::ui::content::find::set(context, None);
        }
        if question_open {
            // The question sheet stays until it is answered or skipped.
            context.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        } else {
            self.escape(context);
        }
        let sidebar_progress = context.animate_bool_with_time(
            egui::Id::new("sidebar-visibility"),
            self.state.sidebar_open,
            0.25,
        );
        let sidebar_openness = sidebar_progress * sidebar_progress * (3. - 2. * sidebar_progress);
        self.header(context, sidebar_openness);
        self.sidebar(context, sidebar_openness);
        if let Some(notice) = self.notice.clone() {
            let unreadable = self.unreadable.is_some();
            let kept = self.data_kept;
            // Only a damaged file is replaced, as only one is set aside.
            let backup = self
                .unreadable
                .as_ref()
                .filter(|_| !kept)
                .and_then(crate::storage::Store::latest_backup);
            let (mut set_aside, mut open, mut restore, mut dismissed) =
                (false, false, false, false);
            egui::TopBottomPanel::bottom("notice").show(context, |ui| {
                ui.add(egui::Label::new(notice).wrap());
                if unreadable {
                    ui.horizontal_wrapped(|ui| {
                        if let Some(backup) = &backup {
                            restore = ui
                                .button(tf!(
                                    "换上 {} 的副本",
                                    "Restore the copy from {}",
                                    super::persistence::backup_day(backup)
                                ))
                                .on_hover_text(t!(
                                    "把读不出的数据库移到数据目录下的 unreadable-<时间> 文件夹，换上每天自动保存的这份副本，然后请重新打开 Janus。这一天之后的对话不在其中。",
                                    "Moves the unreadable database to an unreadable-<time> folder in the data folder and puts this daily copy in its place; then reopen Janus. Chats after that day are not in it."
                                ))
                                .clicked();
                        }
                        set_aside = !kept
                            && ui
                            .button(t!("备份原数据并重新开始", "Back up and start fresh"))
                            .on_hover_text(
                                t!(
                                    "把读不出的数据库和附件移到数据目录下的 unreadable-<时间> 文件夹，然后从当前状态开始重新保存",
                                    "Moves the unreadable database and attachments to an unreadable-<time> folder in the data folder, then starts saving again from the current state."
                                ),
                            )
                            .clicked();
                        open = ui.button(t!("打开数据目录", "Open data folder")).clicked();
                    });
                } else {
                    ui.horizontal_wrapped(|ui| {
                        open = ui.button(t!("打开数据目录", "Open data folder")).clicked();
                        dismissed = ui.button(t!("知道了", "Dismiss")).clicked();
                    });
                }
            });
            if dismissed {
                self.notice = None;
            }
            if restore {
                self.restore_backup();
            } else if set_aside {
                self.set_aside_unreadable();
            }
            if open {
                self.data_action(
                    context,
                    crate::ui::pages::settings::DataAction::OpenDirectory,
                );
            }
        }
        if self.crashes > 0 {
            self.crash_notice(context);
        }
        self.updates.poll();
        if let Some(version) = self.updates.notice.clone() {
            self.update_notice(context, &version);
        }
        if self.page == Page::Settings {
            self.settings_page(context);
        } else {
            let empty = self
                .current_index()
                .is_none_or(|index| self.state.chats[index].messages.is_empty());
            if !empty {
                egui::TopBottomPanel::bottom("composer-bottom")
                    .show_separator_line(false)
                    .frame(
                        Frame::NONE
                            .fill(theme::palette(context).main)
                            .inner_margin(Margin::symmetric(24, 14)),
                    )
                    .show(context, |ui| {
                        self.composer(ui);
                    });
            }
            egui::CentralPanel::default()
                .frame(
                    Frame::NONE
                        .fill(theme::palette(context).main)
                        .inner_margin(Margin::symmetric(if empty { 24 } else { 0 }, 0)),
                )
                .show(context, |ui| {
                    if empty {
                        // A key the user keeps for a provider comes before a local model.
                        let offer = self
                            .environment_key
                            .map(|(provider, variable)| {
                                welcome::Offer::Environment(provider, variable)
                            })
                            .or(self
                                .local_server
                                .map(|(server, models)| welcome::Offer::Local(server, models)));
                        // None while the history could not be read.
                        let index = self.current_index();
                        let recent = index
                            .map(|index| self.recent_workspaces(index))
                            .unwrap_or_default();
                        let chat = index.map(|index| &self.state.chats[index]);
                        let folder = chat.and_then(|chat| chat.workspace.as_deref());
                        let start = if self.needs_service() {
                            welcome::Start::Service(offer)
                        } else if let Some(folder) = folder {
                            if chat.is_some_and(|chat| chat.draft.trim().is_empty()) {
                                let code = holds_code(ui.ctx(), folder);
                                welcome::Start::Task { code }
                            } else {
                                welcome::Start::Nothing
                            }
                        } else {
                            welcome::Start::Folder(&recent)
                        };
                        match welcome::show(ui, start, |ui| self.composer(ui)) {
                            Some(welcome::Action::AddService(None)) => self.open_service_settings(),
                            Some(welcome::Action::AddService(Some(provider))) => {
                                self.add_service_of(ui.ctx(), provider)
                            }
                            Some(welcome::Action::ChooseFolder) => {
                                self.choose_workspace();
                                context.request_repaint();
                            }
                            Some(welcome::Action::OpenFolder(folder)) => {
                                self.change_workspace(Some(&folder));
                                context.request_repaint();
                            }
                            Some(welcome::Action::Ask(text)) => {
                                if let Some(index) = index {
                                    let chat = &mut self.state.chats[index];
                                    chat.draft = text.into();
                                    chat.touch();
                                    self.dirty = true;
                                    self.focus_input = true;
                                }
                            }
                            Some(welcome::Action::UseLocalServer(server)) => {
                                self.use_local_server(server)
                            }
                            Some(welcome::Action::UseEnvironmentKey(provider)) => {
                                self.use_environment_key(provider)
                            }
                            Some(welcome::Action::ImportSettings) => self.data_action(
                                ui.ctx(),
                                crate::ui::pages::settings::DataAction::ImportSettings,
                            ),
                            None => {}
                        }
                    } else {
                        self.conversation(ui);
                    }
                });
        }
        self.question_window(context);
        self.rename_window(context);
        self.chat_instructions_window(context);
        self.sent_window(context);
        self.attachment_preview_window(context);
        self.confirm_window(context);
        self.sync_preview(context);
        crate::ui::pictures::release_unseen(context);
        self.autosave_settings(context);
        #[cfg(target_os = "macos")]
        let unobstructed = !self.dialog_open();
        #[cfg(target_os = "macos")]
        if let Some(scrollbars) = &mut self.native_scrollbars {
            scrollbars.sync(context, unobstructed);
        }
        self.dispatch_background_requests();
        // The model menu opens with the message field, which only the chat page shows.
        if self.page != previous_page
            || self.model_menu_requested && self.page == crate::ui::pages::Page::Chat
        {
            context.request_repaint();
        }
        self.autosave_state(context);
        self.toast(context, sidebar_openness);
        if self.dirty {
            context.request_repaint_after(Duration::from_secs(1));
        }
    }
}

/// Whether `folder` looks like a project of source code: what makes it one at its top.
/// Looked up once for each folder, as one on a network share that is gone takes seconds.
fn holds_code(context: &egui::Context, folder: &std::path::Path) -> bool {
    const SIGNS: [&str; 14] = [
        ".git",
        "src",
        "Cargo.toml",
        "package.json",
        "pyproject.toml",
        "setup.py",
        "requirements.txt",
        "go.mod",
        "pom.xml",
        "build.gradle",
        "build.gradle.kts",
        "CMakeLists.txt",
        "Makefile",
        "composer.json",
    ];
    let id = egui::Id::new("workspace-holds-code").with(folder);
    if let Some(known) = context.data(|data| data.get_temp(id)) {
        return known;
    }
    let found = SIGNS.iter().any(|name| folder.join(name).exists());
    context.data_mut(|data| data.insert_temp(id, found));
    found
}

impl JanusApp {
    /// Points out crash reports from earlier runs until it is dismissed.
    fn crash_notice(&mut self, context: &egui::Context) {
        let (mut open, mut report, mut dismiss) = (false, false, false);
        egui::TopBottomPanel::bottom("crash-notice").show(context, |ui| {
            ui.add(
                egui::Label::new(t!(
                    "Janus 上次运行时出现内部错误，已保存错误报告。反馈问题时附上报告有助于修复；分享前请检查其中是否有不想公开的内容。",
                    "Janus ran into an internal error last time and saved a report. Attaching it to an issue helps get it fixed; check it for anything private before sharing."
                ))
                .wrap(),
            );
            ui.horizontal(|ui| {
                open = ui
                    .button(t!("打开报告文件夹", "Open reports folder"))
                    .clicked();
                report = ui.button(t!("反馈问题", "Report an issue")).clicked();
                dismiss = ui.button(t!("关闭", "Dismiss")).clicked();
            });
        });
        if open && let Err(error) = super::settings_data::open_folder(&crate::crash::directory()) {
            self.show_toast(error, true);
        }
        if report {
            context.open_url(egui::OpenUrl::new_tab(
                crate::ui::pages::settings::bug_report_url(),
            ));
        }
        if dismiss || report {
            self.crashes = 0;
        }
    }

    /// Points out a newer release found when Janus started, until it is answered.
    fn update_notice(&mut self, context: &egui::Context, version: &str) {
        let (mut download, mut skip, mut later) = (false, false, false);
        egui::TopBottomPanel::bottom("update-notice").show(context, |ui| {
            ui.add(
                egui::Label::new(tf!(
                    "Janus {version} 已发布，当前版本是 {}。",
                    "Janus {version} is available. You have {}.",
                    env!("CARGO_PKG_VERSION")
                ))
                .wrap(),
            );
            ui.horizontal(|ui| {
                download = ui.button(t!("下载新版本", "Download")).clicked();
                skip = ui.button(t!("跳过这个版本", "Skip this version")).clicked();
                later = ui.button(t!("以后再说", "Not now")).clicked();
            });
        });
        if download {
            // The installer for this computer where the release has one, else its page.
            let address = match &self.updates.status {
                crate::ui::pages::settings::UpdateStatus::Available {
                    download: Some(address),
                    ..
                } => address.clone(),
                _ => concat!(env!("CARGO_PKG_REPOSITORY"), "/releases/latest").to_owned(),
            };
            context.open_url(egui::OpenUrl::new_tab(address));
        }
        if skip && let Some(numbers) = super::updates::numbers(version) {
            self.state.settings.preferences.skipped_update = numbers;
            self.settings_draft.preferences.skipped_update = numbers;
            self.dirty = true;
        }
        if download || skip || later {
            self.updates.notice = None;
        }
    }
}

impl JanusApp {
    /// The chats in the order the sidebar lists them, as the shortcuts that go through
    /// them count: with the sidebar hidden, a search left in it narrows nothing.
    fn listed(&mut self) -> Vec<u64> {
        let matches = self
            .state
            .sidebar_open
            .then(|| self.search_matches())
            .flatten();
        crate::ui::layout::sidebar::listed(
            &self.state.chats,
            matches.as_deref(),
            self.state.settings.preferences.chats_by_folder,
        )
        .iter()
        .map(|chat| chat.id)
        .collect()
    }

    /// Opens the chat `step` places after the open one in the sidebar's order, going
    /// round from either end; from outside the list, the first or the last one.
    fn step_chat(&mut self, step: isize) {
        let listed = self.listed();
        if listed.is_empty() {
            return;
        }
        let open = self.state.selected.filter(|_| self.page == Page::Chat);
        let count = listed.len() as isize;
        let next = match open.and_then(|open| listed.iter().position(|id| *id == open)) {
            Some(place) => (place as isize + step).rem_euclid(count),
            None if step > 0 => 0,
            None => count - 1,
        };
        self.select_chat(listed[next as usize]);
    }
}
