use super::JanusApp;
use super::Page;
use crate::ui::{pages::welcome, theme};
use eframe::egui::{self, Frame, Key, Margin, Modifiers};
use std::time::Duration;

impl JanusApp {
    pub(super) fn sync_preview(&mut self, context: &egui::Context) {
        let request = self.pending_preview.take();
        let unobstructed = self.rename.is_none()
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
        let previous_page = self.page;
        self.events();
        self.dropped_attachments(context);
        self.prepare_question(context);
        let question_open = self.question_open();
        if !question_open && context.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::N)) {
            self.new_chat();
        }
        if !question_open && context.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Comma)) {
            self.open_settings();
        }
        if context.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) && !question_open {
            if self.rename.is_some() {
                self.rename = None;
            } else if context.memory(|memory| memory.any_popup_open()) {
                context.memory_mut(|memory| memory.close_popup());
            } else if self.page != Page::Chat {
                self.close_preferences();
            } else if self
                .editing
                .as_ref()
                .is_some_and(|edit| Some(edit.chat) == self.state.selected)
            {
                self.editing = None;
                self.focus_input = true;
            } else if let Some(id) = self.state.selected {
                self.stop(id);
            }
        }
        let sidebar_progress = context.animate_bool_with_time(
            egui::Id::new("sidebar-visibility"),
            self.state.sidebar_open,
            0.25,
        );
        let sidebar_openness = sidebar_progress * sidebar_progress * (3. - 2. * sidebar_progress);
        self.header(context, sidebar_openness);
        self.sidebar(context, sidebar_openness);
        if let Some(notice) = self.notice.as_deref() {
            egui::TopBottomPanel::bottom("notice").show(context, |ui| {
                ui.label(notice);
            });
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
                        welcome::show(ui, |ui| self.composer(ui));
                    } else {
                        self.conversation(ui);
                    }
                });
        }
        self.question_window(context);
        self.rename_window(context);
        self.sync_preview(context);
        self.autosave_settings(context);
        #[cfg(target_os = "macos")]
        let unobstructed = self.rename.is_none();
        #[cfg(target_os = "macos")]
        if let Some(scrollbars) = &mut self.native_scrollbars {
            scrollbars.sync(context, unobstructed);
        }
        self.dispatch_background_requests();
        if self.page != previous_page || self.model_menu_requested {
            context.request_repaint();
        }
        self.autosave_state(context);
        self.toast(context, sidebar_openness);
        if self.dirty {
            context.request_repaint_after(Duration::from_secs(1));
        }
    }

    fn on_exit(&mut self, #[cfg(not(target_os = "windows"))] _gl: Option<&eframe::glow::Context>) {
        self.questions.clear();
        for tools in self.tool_sessions.values() {
            tools.shutdown();
        }
        self.save_settings();
        for (_, job) in self.active.drain() {
            let _ = job.cancel.send(());
        }
        self.dirty = true;
        let _ = self.save_state();
    }
}
