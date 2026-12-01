use super::{Chat, Message, Role};
use crate::domain::{
    SYSTEM,
    execution::{StepKind, StepStatus},
    transcript::{RecordedCall, RecordedTurn, Replay},
};

/// Stands in for an interrupted reply in the tool loop's conversation.
const STOPPED_REPLY: &str = "[The user stopped this reply before it finished.]";

impl Chat {
    /// The tool calls and their full results behind the reply at `position`.
    /// `recall` pages are left out: they repeat results already listed here, and a later
    /// search would otherwise find each fact again inside its own earlier answers.
    fn tool_results(&self, position: usize) -> Option<Replay> {
        let traces: Vec<_> = self
            .traces
            .iter()
            .filter(|trace| trace.message == position)
            .collect();
        // A tool step's id is its model step's id with `model:` turned into `tool:`,
        // followed by the call's index; only the model step records the tool's name.
        let recalls: std::collections::HashSet<String> = traces
            .iter()
            .flat_map(|trace| &trace.steps)
            .filter(|step| step.kind == StepKind::Model)
            .filter_map(|step| step.turn.as_ref().map(|turn| (step, turn)))
            .flat_map(|(step, turn)| {
                turn.calls
                    .iter()
                    .filter(|call| call.name == "recall")
                    .map(move |call| {
                        format!("{}:{}", step.id.replacen("model:", "tool:", 1), call.index)
                    })
            })
            .collect();
        let steps: Vec<_> = traces
            .iter()
            .flat_map(|trace| &trace.steps)
            .filter(|step| step.kind == StepKind::Tool && !step.output.is_empty())
            .filter(|step| !recalls.contains(&step.id))
            .collect();
        if steps.is_empty() {
            return None;
        }
        Some(Replay {
            turn: RecordedTurn {
                origin: None,
                text: String::new(),
                calls: steps
                    .iter()
                    .enumerate()
                    .map(|(index, step)| RecordedCall {
                        index: index as u64,
                        id: step.id.clone(),
                        name: step.title.clone(),
                        arguments: step.arguments.clone(),
                    })
                    .collect(),
                output: Vec::new(),
                reasoning: None,
            },
            results: steps.iter().map(|step| step.output.clone()).collect(),
        })
    }

    fn stopped(&self, position: usize) -> bool {
        self.traces
            .iter()
            .filter(|trace| trace.message == position)
            .flat_map(|trace| &trace.steps)
            .any(|step| step.status == StepStatus::Stopped)
    }

    pub(crate) fn context(&self) -> Vec<Message> {
        let mut messages = vec![Message {
            replay: None,
            attachments: Vec::new(),
            reasoning_content: None,
            role: Role::System,
            content: SYSTEM.into(),
        }];
        if self.workspace.is_some() {
            // The tool loop rebuilds its own frame and sends the latest earlier requests
            // with their replies, so it needs their text, but never their replayed tool
            // turns: those belong to the request that made them.
            let last = self.messages.iter().rposition(|m| m.role == Role::User);
            for (index, message) in self.messages.iter().enumerate() {
                if message.role == Role::System
                    || (message.content.is_empty() && Some(index) != last)
                {
                    continue;
                }
                let mut message = Message {
                    replay: None,
                    attachments: if Some(index) == last {
                        message.attachments.clone()
                    } else {
                        Vec::new()
                    },
                    reasoning_content: None,
                    role: message.role.clone(),
                    content: message.content.clone(),
                };
                if let Some(command) = self.commands.get(&index) {
                    message.content = command.expand(&message.content);
                }
                // A reply the user interrupted is not an answer to build on: the model
                // learns that it was stopped, not what it had half written.
                if message.role == Role::Assistant && self.stopped(index) {
                    message.content = STOPPED_REPLY.into();
                }
                // The tool results behind an earlier reply ride along so the tool loop can
                // offer them to `recall`; they are never sent to the model as a replayed turn.
                if message.role == Role::Assistant {
                    message.replay = self.tool_results(index);
                }
                messages.push(message);
                if Some(index) == last {
                    break;
                }
            }
            return messages;
        }
        for (position, message) in self.messages.iter().enumerate() {
            if message.role == Role::Assistant && self.replay_message(position, &mut messages) {
                continue;
            }
            for step in self
                .traces
                .iter()
                .filter(|t| t.message == position)
                .flat_map(|t| &t.steps)
                .filter(|s| s.kind == StepKind::Tool && s.status == StepStatus::Completed)
            {
                let Ok(value) = serde_json::from_str::<serde_json::Value>(&step.output) else {
                    continue;
                };
                if value
                    .get("questions")
                    .is_some_and(serde_json::Value::is_array)
                    && value
                        .get("answers")
                        .is_some_and(serde_json::Value::is_array)
                {
                    messages.push(Message {
                        replay: None,
                        attachments: Vec::new(),
                        reasoning_content: None,
                        role: Role::User,
                        content: format!("此前结构化提问与我的回答：{value}"),
                    });
                }
            }
            let command = self
                .commands
                .get(&position)
                .filter(|_| message.role == Role::User);
            if !message.content.is_empty() || !message.attachments.is_empty() || command.is_some() {
                messages.push(Message {
                    replay: None,
                    attachments: message.attachments.clone(),
                    role: message.role.clone(),
                    content: command.map_or_else(
                        || message.content.clone(),
                        |command| command.expand(&message.content),
                    ),
                    reasoning_content: message.reasoning_content.clone(),
                });
            }
        }
        messages
    }
}
