use super::Page;
use super::{BackgroundRequest, ConnectionStatus, JanusApp};
use crate::agent::Event;

impl JanusApp {
    /// Notes that the user may want to come back: a question waits for them, which
    /// outranks a reply that finished.
    fn call_attention(&mut self, kind: eframe::egui::UserAttentionType) {
        use eframe::egui::UserAttentionType::Critical;
        if self.state.settings.preferences.attention && self.attention != Some(Critical) {
            self.attention = Some(kind);
        }
    }

    pub(super) fn events(&mut self) {
        while let Ok(event) = self.receiver.try_recv() {
            match event {
                Event::AttachmentsAdded {
                    chat,
                    load,
                    result,
                    pasted,
                    skipped,
                } => self.attachments_added(chat, load, result, pasted, skipped),
                Event::LinksRead {
                    chat,
                    links,
                    added,
                    failed,
                } => self.links_read(chat, links, added, failed),
                Event::DataExported { result } => {
                    self.data_busy = false;
                    match result {
                        Ok(0) => self.show_toast(t!("对话已导出", "Chats exported"), false),
                        Ok(left_out) => {
                            let attachments =
                                crate::i18n::count(left_out, "attachment", "attachments");
                            self.show_toast(
                                tf!(
                                    "对话已导出；{left_out} 个附件已无法读取或超出导出大小，未包含在内",
                                    "Chats exported; {attachments} left out, as they could no longer be read or were too large"
                                ),
                                false,
                            )
                        }
                        Err(error) => self.show_toast(error, true),
                    }
                }
                Event::DataImported { result } => {
                    self.data_busy = false;
                    match result {
                        Ok(imported) => self.import(imported),
                        Err(error) => self.show_toast(error, true),
                    }
                }
                Event::Question {
                    chat,
                    request,
                    session,
                    prompt,
                    reply,
                } if self.active.get(&chat).is_some_and(|a| a.request == request)
                    && self
                        .tool_sessions
                        .get(&chat)
                        .is_some_and(|s| s.id() == session)
                    && !reply.is_closed() =>
                {
                    self.questions.insert(
                        chat,
                        super::interactions::PendingQuestion {
                            request,
                            form: crate::ui::components::question::QuestionForm::new(prompt),
                            reply,
                        },
                    );
                    if self.state.selected == Some(chat) {
                        self.focus_input = false;
                    }
                    self.call_attention(eframe::egui::UserAttentionType::Critical);
                }
                Event::Step {
                    chat,
                    request,
                    step,
                } if self
                    .active
                    .get(&chat)
                    .is_some_and(|job| job.request == request)
                    || matches!(&step, crate::domain::execution::StepUpdate::Snapshot(step)
                        if step.kind == crate::domain::execution::StepKind::Tool
                        && step.status != crate::domain::execution::StepStatus::Running) =>
                {
                    if let Some(chat) = self.state.chats.iter_mut().find(|item| item.id == chat) {
                        chat.apply_step(request, step);
                        self.dirty = true;
                    }
                }
                Event::Delta {
                    chat,
                    request,
                    text,
                } if self
                    .active
                    .get(&chat)
                    .is_some_and(|job| job.request == request) =>
                {
                    if let Some(chat) = self.state.chats.iter_mut().find(|c| c.id == chat) {
                        chat.append_answer(&text);
                        self.dirty = true;
                    }
                }
                Event::Retract {
                    chat,
                    request,
                    bytes,
                } if self
                    .active
                    .get(&chat)
                    .is_some_and(|job| job.request == request) =>
                {
                    if let Some(chat) = self.state.chats.iter_mut().find(|c| c.id == chat) {
                        chat.retract_answer(bytes);
                        self.dirty = true;
                    }
                }
                Event::ContextUsage {
                    chat,
                    request,
                    usage,
                } if self
                    .active
                    .get(&chat)
                    .is_some_and(|job| job.request == request) =>
                {
                    if let Some(chat) = self.state.chats.iter_mut().find(|c| c.id == chat) {
                        chat.context_usage = Some(usage);
                        chat.touch();
                        self.dirty = true;
                    }
                }
                Event::Finished {
                    chat,
                    request,
                    error,
                } if self
                    .active
                    .get(&chat)
                    .is_some_and(|job| job.request == request) =>
                {
                    // A title goes only to the service and model the chat just used, and
                    // only while that service is still on, unchanged and answered without
                    // failing over: the exchange never goes anywhere it had not gone.
                    let route =
                        self.active
                            .remove(&chat)
                            .and_then(|job| job.route)
                            .filter(|route| {
                                crate::inference::service_healthy(route)
                                    && self.state.settings.services().any(|service| {
                                        service.id == route.id
                                            && self.state.settings.service_available(service)
                                            && service.base_url == route.base_url
                                            && service.api_key == route.api_key
                                    })
                            });
                    self.questions.remove(&chat);
                    // A failed reply sends nothing after it; the message stays in the field.
                    if error.is_some() {
                        self.send_after.remove(&chat);
                    }
                    let mut exchange = None;
                    if let Some(chat) = self.state.chats.iter_mut().find(|c| c.id == chat) {
                        chat.finish(error);
                        exchange = chat
                            .title_request()
                            .map(|exchange| (chat.title.clone(), exchange));
                    }
                    if let Some(((expected, exchange), settings)) = exchange.zip(route) {
                        self.background_requests.push(BackgroundRequest::Title {
                            settings,
                            chat,
                            expected,
                            exchange,
                        });
                    }
                    self.dirty = true;
                    // Cleared at once when the chat is the one in view.
                    self.unseen.insert(chat);
                    self.call_attention(eframe::egui::UserAttentionType::Informational);
                    self.send_waiting(chat);
                }
                // A reply stopped to redo an exchange has ended: its files go back, and the
                // exchange is written again, unless something else began there meanwhile.
                Event::Finished { chat, request, .. }
                    if self
                        .after_stop
                        .get(&chat)
                        .is_some_and(|(stopped, _)| *stopped == request) =>
                {
                    if let Some((_, pending)) = self.after_stop.remove(&chat)
                        && !self.active.contains_key(&chat)
                    {
                        self.confirmed(pending);
                    }
                }
                Event::Titled {
                    chat,
                    expected,
                    question,
                    title,
                } => {
                    // Renamed or edited meanwhile: the newer title stays.
                    if let Some(chat) = self.state.chats.iter_mut().find(|c| c.id == chat) {
                        self.dirty |= chat.suggest_title(&expected, &question, title);
                    }
                }
                Event::Models {
                    service,
                    generation,
                    result,
                } if generation == self.models_generation => {
                    self.models_received(service, result);
                }
                Event::ModelReasoning {
                    service,
                    generation,
                    profiles,
                } if generation == self.models_generation => {
                    self.reasoning_received(service, profiles);
                }
                Event::ModelContexts {
                    service,
                    generation,
                    contexts,
                    updated_at,
                } if generation == self.models_generation => {
                    self.contexts_received(service, contexts, updated_at);
                }
                Event::ServiceMoved {
                    service,
                    from,
                    to,
                    key,
                } => {
                    self.service_moved(service, &from, &key, to);
                }
                Event::LocalServer { server, models } if self.needs_service() => {
                    self.local_server = Some((server, models));
                }
                Event::EnvironmentKey { provider, variable } if self.needs_service() => {
                    self.environment_key = Some((provider, variable));
                }
                Event::ConnectionTest { generation, result }
                    if self.page == Page::Settings && generation == self.connection_generation =>
                {
                    self.connection_status = match result {
                        Ok(elapsed) => ConnectionStatus::Connected(elapsed),
                        Err(error) => ConnectionStatus::Failed(error),
                    };
                }
                _ => {}
            }
        }
    }
}
