mod find;
mod history;
mod timeline;

pub(crate) use find::Find;

use crate::{
    domain::{Chat, Role, execution::StepStatus},
    ui::{
        components::{
            message,
            message_editor::{self, EditAction, MessageEdit},
            terminals,
        },
        content::PreviewRequest,
        layout::{centered, scroll},
        theme,
    },
};
use eframe::egui::{self, Frame, Margin, RichText, ScrollArea};
use std::time::Duration;

pub(crate) struct Conversation<'a> {
    pub chat: &'a Chat,
    pub reply_request: Option<u64>,
    pub editing: &'a mut Option<MessageEdit>,
    pub preview: &'a mut Option<PreviewRequest>,
    pub terminals: &'a [crate::domain::terminal::TerminalSnapshot],
    pub find: &'a mut Option<Find>,
    /// The models a reply can be written again with.
    pub models: &'a [String],
    /// Where model prices are looked up.
    pub settings: &'a crate::domain::Settings,
    /// The MCP servers the running request waits for before it is sent.
    pub starting: &'a [String],
}

pub(crate) enum Action {
    None,
    Edit(usize),
    CancelEdit,
    SubmitEdit,
    Restart(usize, String),
    StopProcess(String),
    /// Put back the files the reply at this position changed.
    UndoChanges(usize),
    /// Copy the chat up to the reply at this position into a new chat.
    Branch(usize),
    /// Ask the model to go on from a reply that hit its output limit.
    Continue,
    /// Like `Restart`, after switching the chat to this model.
    RestartWith(usize, String, String),
    /// Show another of the replies to the message at this position.
    ShowReply(usize, usize),
}

/// What a request that has shown nothing yet is doing: waiting for `servers` to start,
/// which the first time may take a while as a package is downloaded, or starting.
fn starting(servers: &[String]) -> String {
    match servers {
        [] => t!("正在启动请求…", "Starting request…").to_owned(),
        [server] => tf!(
            "正在等待 MCP 服务器 {server} 启动…",
            "Waiting for the MCP server {server} to start…"
        ),
        _ => {
            let servers = servers.join(t!("、", ", "));
            tf!(
                "正在等待 MCP 服务器 {servers} 启动…",
                "Waiting for the MCP servers {servers} to start…"
            )
        }
    }
}

/// Far above the newest message, a round button over the bottom of the view takes the
/// reader back down to it.
fn newest_button<R>(ui: &egui::Ui, chat: u64, scrolled: &egui::scroll_area::ScrollAreaOutput<R>) {
    let view = scrolled.inner_rect;
    let below = scrolled.content_size.y - view.height() - scrolled.state.offset.y;
    if below < 240. {
        return;
    }
    let size = 36.;
    let clicked = egui::Area::new(egui::Id::new(("newest-message", chat)))
        .fixed_pos(egui::pos2(
            view.center().x - size / 2. - 1.,
            view.bottom() - size - 14.,
        ))
        .show(ui.ctx(), |ui| {
            theme::floating_frame(ui.ctx())
                .corner_radius(size / 2. + 1.)
                .inner_margin(1)
                .show(ui, |ui| {
                    crate::ui::atoms::circle_button(
                        ui,
                        crate::ui::atoms::Icon::ChevronDown,
                        t!("回到最新消息", "Back to the newest message"),
                        size,
                    )
                    .clicked()
                })
                .inner
        })
        .inner;
    if clicked {
        scroll::request_bottom(ui, ("messages", chat));
        hold_for_find(ui, chat, false);
        ui.ctx().request_repaint();
    }
}

/// Whether the find bar went to a match the reader is looking at, which new output must
/// not pull the view away from, until they send a message or go back to the newest.
fn hold_for_find(ui: &egui::Ui, chat: u64, hold: bool) {
    ui.data_mut(|data| data.insert_temp(egui::Id::new(("find-holds-view", chat)), hold));
}

fn held_for_find(ui: &egui::Ui, chat: u64) -> bool {
    ui.data(|data| data.get_temp::<bool>(egui::Id::new(("find-holds-view", chat))))
        .unwrap_or(false)
}

/// Marks the message the find bar is on, from `top` to the cursor, and scrolls to it.
fn show_found(ui: &egui::Ui, top: f32, marker: egui::layers::ShapeIdx, scroll: bool) {
    let column = ui.max_rect();
    let rect = egui::Rect::from_min_max(
        egui::pos2(column.left(), top),
        egui::pos2(column.right(), (ui.cursor().min.y - 24.).max(top + 1.)),
    );
    let bar = egui::Rect::from_min_max(
        egui::pos2(rect.left() - 14., rect.top()),
        egui::pos2(rect.left() - 11., rect.bottom()),
    );
    ui.painter().set(
        marker,
        egui::Shape::rect_filled(bar, 2., egui::Color32::from_rgb(235, 175, 0)),
    );
    if scroll {
        let tall = rect.height() > ui.clip_rect().height() * 0.8;
        ui.scroll_to_rect(
            rect,
            Some(if tall {
                egui::Align::Min
            } else {
                egui::Align::Center
            }),
        );
    }
}

fn previous_user(chat: &Chat, end: usize) -> Option<(usize, String)> {
    chat.messages[..end]
        .iter()
        .enumerate()
        .rev()
        .find(|(_, message)| message.role == Role::User)
        .map(|(position, message)| (position, message.content.clone()))
}

pub(crate) fn show(ui: &mut egui::Ui, props: Conversation<'_>) -> Action {
    let chat = props.chat;
    let id = chat.id;
    let busy = props.reply_request.is_some();
    if let Some(request) = props.reply_request {
        let key = egui::Id::new(("latest-submission", id));
        let previous = ui.data_mut(|data| data.get_temp::<u64>(key));
        if previous != Some(request) {
            ui.data_mut(|data| data.insert_temp(key, request));
            scroll::request_bottom(ui, ("messages", id));
            hold_for_find(ui, id, false);
        }
    }
    let mut traces_by_message: std::collections::HashMap<usize, Vec<_>> =
        std::collections::HashMap::new();
    for trace in &chat.traces {
        traces_by_message
            .entry(trace.message)
            .or_default()
            .push(trace);
    }
    let target = find::show(ui, ui.max_rect(), chat, props.find);
    if let Some(target) = target.as_ref().filter(|target| target.scroll) {
        history::reveal(ui, chat, target.position);
        hold_for_find(ui, id, true);
    }
    let held = target.is_some() && held_for_find(ui, id);
    // Opened on the match the find bar is on, or else on the newest message.
    if target.is_none() {
        scroll::open_at_bottom(ui, ("messages", id));
    }
    let mut retry = false;
    let mut resume = false;
    let mut edit_message = None;
    let mut restart = None;
    let mut restart_model = None;
    let mut undo = None;
    let mut branch = None;
    let mut show_reply = None;
    let mut submit_edit = false;
    let mut cancel_edit = false;
    let mut stop_process = None;
    // File names in replies link to the files in the chat's folder.
    crate::ui::content::file_links::set_folder(ui.ctx(), chat.workspace.as_deref());
    let scrolled = scroll::show(
        ui,
        ("messages", id),
        ScrollArea::vertical()
            .auto_shrink([false, false])
            // While the find bar shows a message, new output must not pull the view away.
            .stick_to_bottom(theme::preferences(ui.ctx()).follow_output && !held),
        |ui| {
            Frame::NONE
                .inner_margin(Margin::symmetric(24, 0))
                .show(ui, |ui| {
                    centered(ui, theme::CONTENT_WIDTH, |ui| {
                        ui.add_space(20.);
                        let (start, kept) = history::start(ui, chat);
                        for (position, message) in chat.messages.iter().enumerate().skip(start) {
                            // Earlier messages were just loaded above this one, which
                            // stays at the top of the view instead of moving down.
                            if kept == Some(position) {
                                ui.scroll_to_rect_animation(
                                    egui::Rect::from_min_size(ui.cursor().min, egui::vec2(1., 1.)),
                                    Some(egui::Align::Min),
                                    egui::style::ScrollAnimation::none(),
                                );
                            }
                            let traces = traces_by_message
                                .get(&position)
                                .map(Vec::as_slice)
                                .unwrap_or_default();
                            let row = history::Row::new(ui, chat, position, traces);
                            // The reply being written changes every frame; a finished one
                            // keeps its measured room while out of view, as the others do.
                            let dynamic = busy && position + 1 == chat.messages.len()
                                || props.editing.as_ref().is_some_and(|edit| {
                                    edit.chat == id && edit.position == position
                                })
                                || traces.iter().any(|trace| {
                                    trace
                                        .steps
                                        .iter()
                                        .any(|step| step.status == StepStatus::Running)
                                });
                            let found =
                                target.as_ref().filter(|target| target.position == position);
                            let dynamic = dynamic || found.is_some_and(|target| target.scroll);
                            let top = ui.cursor().min.y;
                            let marker = found.map(|_| ui.painter().add(egui::Shape::Noop));
                            if !row.skip(ui, dynamic) {
                                ui.push_id((id, position), |ui| {
                                    if message.role == Role::User {
                                        if let Some(edit) = props.editing.as_mut().filter(|edit| {
                                            edit.chat == id && edit.position == position
                                        }) {
                                            let action = message_editor::show(
                                                ui,
                                                edit,
                                                &message.attachments,
                                                chat.commands.contains_key(&position),
                                                false,
                                            );
                                            submit_edit |= action == EditAction::Submit;
                                            cancel_edit |= action == EditAction::Cancel;
                                        } else {
                                            if message::user_with_attachments(
                                                ui,
                                                if message.content.is_empty() {
                                                    chat.commands
                                                        .get(&position)
                                                        .map_or("", |command| command.name.as_str())
                                                } else {
                                                    &message.content
                                                },
                                                &message.attachments,
                                                chat.commands
                                                    .get(&position)
                                                    .filter(|_| !message.content.is_empty())
                                                    .map(|command| command.name.as_str()),
                                            ) {
                                                edit_message = Some(position);
                                            }
                                        }
                                    } else if let Some(edit) = props
                                        .editing
                                        .as_mut()
                                        .filter(|edit| edit.chat == id && edit.position == position)
                                    {
                                        let action =
                                            message_editor::show(ui, edit, &[], false, true);
                                        submit_edit |= action == EditAction::Submit;
                                        cancel_edit |= action == EditAction::Cancel;
                                    } else if !message.content.trim().is_empty()
                                        || traces.iter().any(|trace| !trace.steps.is_empty())
                                    {
                                        let generation = traces.first().map(|trace| trace.request);
                                        ui.push_id(
                                            ("reply", generation),
                                            |ui| match timeline::show(
                                                ui,
                                                timeline::Reply {
                                                    message,
                                                    traces,
                                                    streaming: busy
                                                        && position + 1 == chat.messages.len(),
                                                    latest: position + 1 == chat.messages.len(),
                                                    // A match the find bar scrolls to must
                                                    // be drawn wherever it is.
                                                    cull: found.is_none(),
                                                    busy,
                                                    undoable: chat.can_undo(position),
                                                    models: props.models,
                                                    settings: props.settings,
                                                    versions: position
                                                        .checked_sub(1)
                                                        .and_then(|asked| chat.versions.get(&asked))
                                                        .map(|versions| message::Versions {
                                                            shown: versions.shown,
                                                            count: versions.count(),
                                                        }),
                                                },
                                                props.preview,
                                            ) {
                                                message::Action::Retry => {
                                                    restart = previous_user(chat, position)
                                                }
                                                message::Action::RetryWith(model) => {
                                                    restart = previous_user(chat, position);
                                                    restart_model = Some(model);
                                                }
                                                message::Action::Undo => undo = Some(position),
                                                message::Action::Branch => branch = Some(position),
                                                message::Action::Edit => {
                                                    edit_message = Some(position)
                                                }
                                                message::Action::Version(index) => {
                                                    show_reply = position
                                                        .checked_sub(1)
                                                        .map(|asked| (asked, index))
                                                }
                                                message::Action::None => {}
                                            },
                                        );
                                    } else if busy
                                        && !traces.iter().any(|trace| !trace.steps.is_empty())
                                    {
                                        ui.label(RichText::new(starting(props.starting)).weak());
                                        if !props.starting.is_empty() {
                                            // Says so once they have started, though the
                                            // request has nothing to show yet.
                                            ui.ctx()
                                                .request_repaint_after(Duration::from_millis(250));
                                        }
                                    }
                                    ui.add_space(24.);
                                });
                                row.record(ui);
                            }
                            if let (Some(target), Some(marker)) = (found, marker) {
                                show_found(ui, top, marker, target.scroll);
                            }
                        }
                        stop_process = terminals::show(ui, props.terminals, props.preview);
                        if let Some(error) = &chat.error {
                            ui.label(
                                RichText::new(error).color(theme::palette(ui.ctx()).error_text()),
                            );
                            ui.horizontal(|ui| {
                                // Retrying a reply cut off at the output limit, or a task
                                // stopped at the round limit, would stop at the same place
                                // and redo the work, so going on from it comes first; so
                                // for one the app closed under.
                                if (error.contains("finish_reason=length")
                                    || error.contains("max_rounds=")
                                    || error.contains("interrupted=closed"))
                                    && ui.button(t!("继续", "Continue")).clicked()
                                {
                                    resume = true;
                                }
                                if ui.button(t!("重试", "Retry")).clicked() {
                                    retry = true;
                                }
                            });
                            ui.add_space(20.);
                        }
                        if busy {
                            ui.ctx().request_repaint_after(Duration::from_millis(40));
                        }
                        ui.add_space(12.);
                    })
                });
        },
    );
    crate::ui::content::file_links::set_folder(ui.ctx(), None);
    newest_button(ui, id, &scrolled);

    if retry && !busy {
        restart = previous_user(chat, chat.messages.len());
    }
    if let Some(session) = stop_process {
        Action::StopProcess(session)
    } else if cancel_edit {
        Action::CancelEdit
    } else if submit_edit {
        Action::SubmitEdit
    } else if let Some(position) = edit_message {
        Action::Edit(position)
    } else if let Some((position, content)) = restart {
        match restart_model {
            Some(model) => Action::RestartWith(position, content, model),
            None => Action::Restart(position, content),
        }
    } else if let Some(position) = undo.filter(|_| !busy) {
        Action::UndoChanges(position)
    } else if let Some(position) = branch.filter(|_| !busy) {
        Action::Branch(position)
    } else if resume && !busy {
        Action::Continue
    } else if let Some((position, index)) = show_reply.filter(|_| !busy) {
        Action::ShowReply(position, index)
    } else {
        Action::None
    }
}
