//! Request dispatch: a tool loop when a workspace is granted, a plain reply otherwise.
mod agent_loop;
mod connectors;
mod parts;
mod timeline;
pub(super) use timeline::Memory as Frame;

use super::{SessionTools, reporter::Reporter, tools::Interaction};
use crate::{
    domain::{Message, Role, Settings, execution::StepUpdate},
    workspace::Workspace,
};
use janus::core::{Cancellation, ModelEvent};

/// What a request adds to the reply being written.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Reply {
    Text(String),
    /// Takes back the last this many bytes: what an abandoned attempt at a round said
    /// before the round was asked again, or a reply refused after it was shown.
    Retract(usize),
}

pub(super) struct Session<'a> {
    pub messages: &'a [crate::domain::Message],
    pub settings: &'a Settings,
    pub workspace: Option<&'a Workspace>,
    pub tools: Option<&'a SessionTools>,
    pub interaction: Option<&'a Interaction>,
}

impl Session<'_> {
    pub(super) async fn run(
        self,
        mut reply: impl FnMut(Reply),
        steps: impl FnMut(StepUpdate),
        cancel: &Cancellation,
    ) -> Result<(), String> {
        // A workspace grants its tools; a chat without one gets only its MCP servers'.
        let tools = self
            .tools
            .filter(|tools| tools.connectors_only() == self.workspace.is_none());
        if let Some(tools) = tools {
            tools.set_disabled(&self.settings.disabled_tool_groups);
            tools.set_mcp(&self.settings.mcp_servers);
            tools.set_approval(self.settings.approval);
            tools.set_images(self.settings.model_takes_images(&self.settings.model));
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return Ok(()),
                result = tools.prepare() => result?,
            }
        }
        let connectors =
            tools.filter(|tools| tools.connectors_only() && !tools.definitions().is_empty());
        let messages =
            super::context::prepare_messages(self.settings, self.messages, self.workspace, tools)?;
        let mut reporter = Reporter::new(steps).with_model(&self.settings.model);
        crate::trace::event(
            || serde_json::json!({"event":"runtime_start","workspace_granted":self.workspace.is_some(),"connectors":connectors.is_some()}),
        );
        let running_before = tools.map(|tools| tools.terminals().ids());
        let work = async {
            if let Some(tools) = tools.filter(|_| self.workspace.is_some()) {
                return agent_loop::run(
                    self.settings,
                    &messages,
                    self.messages,
                    tools,
                    self.interaction,
                    &mut reporter,
                    &mut reply,
                )
                .await;
            }
            if let Some(tools) = connectors {
                let outcome = connectors::run(
                    self.settings,
                    messages.clone(),
                    tools,
                    self.interaction,
                    &mut reporter,
                    &mut reply,
                )
                .await?;
                if let connectors::Outcome::Done = outcome {
                    return Ok(());
                }
            }
            let mut window = self.settings.context_window();
            let mut history = without_tool_rounds(messages);
            // The parts of a reply the output limit cut off, each with what asks for the
            // rest; what the last one ended with; and how many there were.
            let mut said: Vec<Message> = Vec::new();
            let mut end: Option<String> = None;
            let mut cut_off = 0;
            let mut refitted: Option<(String, (usize, usize))> = None;
            let turn = loop {
                // The service has named a shorter one: attached files are quoted as far as
                // the window allows.
                if self.settings.context_window() < window {
                    window = self.settings.context_window();
                    history = without_tool_rounds(super::context::prepare_messages(
                        self.settings,
                        self.messages,
                        self.workspace,
                        tools,
                    )?);
                }
                let messages = [history.as_slice(), said.as_slice()].concat();
                let messages = super::context::fit(self.settings, messages, None);
                let size = |messages: &[Message]| {
                    let bytes = messages.iter().map(|m| m.content.len()).sum::<usize>();
                    (messages.len(), bytes)
                };
                // Fitted again to what was refused, it would only be refused again.
                if let Some((error, refused)) = &refitted
                    && size(&messages) == *refused
                {
                    return Err(error.clone());
                }
                let fitted = size(&messages);
                let mut context = super::context::Context::new(messages, self.interaction);
                let mut live = parts::Live::new(&mut reply, end.as_deref());
                let mut report = |event: super::context::ModelEvent<'_>| match event {
                    ModelEvent::Text(text) => live.text(text),
                    event => reporter.model_event(1 + cut_off, event),
                };
                match context.turn(self.settings, &mut report).await {
                    // Too long as the service counts it: the count is corrected, and the
                    // history, fitted again, goes once more.
                    Err(error)
                        if refitted.is_none()
                            && error.contains(crate::inference::CONTEXT_LIMIT_TAG) =>
                    {
                        live.take_back();
                        refitted = Some((error, fitted));
                    }
                    Err(error) => return Err(error),
                    Ok(mut turn) => {
                        live.settle(&mut turn);
                        if !turn.cut_off() || !turn.calls.is_empty() {
                            break turn;
                        }
                        // It goes on in another call, right where it stopped.
                        cut_off += 1;
                        if !parts::goes_on(&turn, cut_off) {
                            return Err(parts::too_long());
                        }
                        if let Some(words) = parts::last_words(&turn.text) {
                            end = Some(words.to_owned());
                        }
                        said.extend(parts::ask_for_more(&turn));
                        refitted = None;
                    }
                }
            };
            if !turn.calls.is_empty() {
                return Err(t!(
                    "未选择工作区，不能调用本地工具",
                    "No workspace selected, so local tools cannot be used"
                )
                .into());
            }
            Ok(())
        };
        let stopped = async {
            cancel.cancelled().await;
            if let Some(tools) = tools {
                tools.finish_change().await;
            }
        };
        tokio::select! {
            biased;
            _ = stopped => {
                if let (Some(tools), Some(before)) = (tools, &running_before) {
                    tools.terminals().stop_since(before);
                }
                // A command stopped midway never reached the sweep after it; what it
                // planted in a repository would run the next time the user runs git.
                if let Some(tools) = tools {
                    tools.sweep_after_stop();
                }
                Ok(())
            }
            result = work => {
                crate::trace::event(||serde_json::json!({"event":"runtime_finish","success":result.is_ok()}));
                // What is tried again after a failure may find the model loaded anew.
                if result.is_err() {
                    crate::domain::context::learned::forget(self.settings);
                }
                result
            },
        }
    }
}

/// Earlier tool rounds go out as the text around them when a request offers no tools, as
/// when a chat's MCP servers are off or unavailable: some services refuse tool calls and
/// results in a request that defines no tools. A reply that was split around its rounds
/// goes back together. What the user answered to the model's questions stays, as words
/// of theirs after the round that asked.
fn without_tool_rounds(messages: Vec<Message>) -> Vec<Message> {
    let mut out: Vec<Message> = Vec::with_capacity(messages.len());
    for mut message in messages {
        let answered: Vec<Message> = message
            .replay
            .take()
            .into_iter()
            .flat_map(|replay| replay.turn.calls.into_iter().zip(replay.results))
            .filter(|(call, _)| call.name == "ask_user")
            .filter_map(|(call, result)| {
                crate::domain::transcript::answers_note(&call.arguments, &result)
            })
            .map(|content| Message::text(Role::User, content))
            .collect();
        // A reply whose rounds said nothing, and that stopped before it did, is no
        // message: services refuse empty text.
        if message.role == Role::Assistant
            && message.content.trim().is_empty()
            && message.attachments.is_empty()
        {
            out.extend(answered);
            continue;
        }
        match out.last_mut() {
            Some(last)
                if message.role == Role::Assistant
                    && last.role == Role::Assistant
                    && message.attachments.is_empty()
                    && last.attachments.is_empty() =>
            {
                if !message.content.trim().is_empty() {
                    let apart = !last.content.ends_with(char::is_whitespace)
                        && !message.content.starts_with(char::is_whitespace);
                    if apart && !last.content.is_empty() {
                        last.content.push_str("\n\n");
                    }
                    last.content.push_str(&message.content);
                }
                if message.reasoning_content.is_some() {
                    last.reasoning_content = message.reasoning_content;
                }
            }
            _ => out.push(message),
        }
        out.extend(answered);
    }
    out
}
