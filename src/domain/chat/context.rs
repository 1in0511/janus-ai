use super::{Chat, Message, Role};
use crate::domain::{
    SYSTEM,
    execution::{StepKind, StepStatus},
    transcript::{RecordedCall, RecordedTurn, Replay},
};

/// Stands in for what a `recall` read back, which its own reference still holds.
const RECALLED: &str =
    r#"{"recalled":"Earlier text read back; recall the reference it named to read it again."}"#;
/// Marks an interrupted reply in the tool loop's conversation, after what it had said.
const STOPPED_REPLY: &str = "[The user stopped this reply before it finished.]";
/// Stands in for a request that ended without a reply (it failed), so the tool results
/// it did produce stay listed with it.
const UNFINISHED_REPLY: &str = "[This request ended with an error before a reply.]";
/// Marks a reply cut short by an error, after what it had said.
const FAILED_REPLY: &str = "[This request ended with an error before it finished.]";
/// Marks a reply stopped by the model's output limit, often while it wrote a whole long
/// file in one call, which then did not run; asked again, it would do the same.
const LIMITED_REPLY: &str = "[This reply stopped at the model's output limit before it finished, so a tool call it was still writing did not run. Keep each reply shorter: write a long file in parts, with write_file and append set to true for each part after the first.]";

impl Chat {
    /// The tool calls and their full results behind the reply at `position`, numbered as
    /// the request numbered them, so a note that names `tool:23` still finds it. What a
    /// `recall` read back is left out: it repeats results already listed here, and a
    /// later search would otherwise find each fact again inside its own earlier answers.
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
            .filter(|step| !step.id.starts_with(super::undo::UNDO_STEP))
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
            // A step closed without a confirmed result (stopped, or interrupted by
            // quitting) holds at most its last progress snapshot, not the tool's result.
            results: steps
                .iter()
                .map(|step| {
                    if recalls.contains(&step.id) {
                        return RECALLED.to_owned();
                    }
                    let interrupted = !step.result_confirmed
                        && matches!(step.status, StepStatus::Stopped | StepStatus::Failed);
                    if !interrupted {
                        step.output.clone()
                    } else {
                        serde_json::json!({
                            "error": "No confirmed result was recorded. The action may have been interrupted after producing side effects. Inspect the current state before deciding whether to repeat it.",
                            "execution_status": "unknown",
                            "last_progress": step.output,
                        })
                        .to_string()
                    }
                })
                .collect(),
        })
    }

    /// The reply at `position` ended with an error: its last model call never completed,
    /// or the request failed after it, as `Chat::finish` records.
    pub(super) fn failed(&self, position: usize) -> bool {
        self.traces
            .iter()
            .filter(|trace| trace.message == position)
            .flat_map(|trace| &trace.steps)
            .rfind(|step| step.kind == StepKind::Model)
            .is_some_and(|step| step.status == StepStatus::Failed)
    }

    /// The request ended at the model's output limit.
    fn cut_off(&self, position: usize) -> bool {
        self.traces
            .iter()
            .filter(|trace| trace.message == position)
            .flat_map(|trace| &trace.steps)
            .rfind(|step| step.kind == StepKind::Model)
            .is_some_and(|step| {
                step.status == StepStatus::Failed && step.detail.contains("finish_reason=length")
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
                // A request that failed before saying anything leaves an empty reply. Its
                // tool results still happened and must stay reachable, or a later request
                // repeats them.
                let replay = if message.role == Role::Assistant {
                    self.tool_results(index)
                } else {
                    None
                };
                // A request of attachments alone, or of a saved prompt with nothing typed
                // beside it, still pairs with its reply.
                let sent_files = message.role == Role::User && !message.attachments.is_empty();
                if message.role == Role::System
                    || (message.content.is_empty()
                        && Some(index) != last
                        && replay.is_none()
                        && !sent_files
                        && !self.commands.contains_key(&index))
                {
                    continue;
                }
                // An earlier request's files other than pictures come along for the tool
                // loop to keep their text within `recall`'s reach; they are not sent again.
                let mut message = Message {
                    replay: None,
                    attachments: if Some(index) == last {
                        message.attachments.clone()
                    } else {
                        message
                            .attachments
                            .iter()
                            .filter(|file| !file.is_image())
                            .cloned()
                            .collect()
                    },
                    reasoning_content: None,
                    role: message.role.clone(),
                    content: message.content.clone(),
                };
                if let Some(command) = self.commands.get(&index) {
                    message.content = command.expand(&message.content);
                }
                // Only the current request's files go along; earlier ones are named, so
                // the model still knows they were sent.
                if sent_files && Some(index) != last {
                    let names: Vec<&str> = self.messages[index]
                        .attachments
                        .iter()
                        .map(|attachment| attachment.name.as_str())
                        .collect();
                    let note = format!("[Sent files: {}]", names.join(", "));
                    if message.content.trim().is_empty() {
                        message.content = note;
                    } else {
                        message.content = format!("{}\n\n{note}", message.content);
                    }
                }
                // A reply that was interrupted or failed keeps what it said, the progress
                // notes beside its tool calls included, marked so the model does not take
                // it for a finished answer.
                if message.role == Role::Assistant {
                    let stopped = self.stopped(index);
                    let cut_off = !stopped && self.cut_off(index);
                    if message.content.trim().is_empty() {
                        message.content = if stopped {
                            STOPPED_REPLY
                        } else if cut_off {
                            LIMITED_REPLY
                        } else {
                            UNFINISHED_REPLY
                        }
                        .into();
                    } else if stopped || self.failed(index) {
                        let mark = if stopped {
                            STOPPED_REPLY
                        } else if cut_off {
                            LIMITED_REPLY
                        } else {
                            FAILED_REPLY
                        };
                        message.content = format!("{}\n\n{mark}", message.content.trim_end());
                    }
                    if let Some(files) = self.undone_files(index).filter(|f| !f.is_empty()) {
                        message.content = format!(
                            "{}\n\n[The user then undid the file changes of this request. These files are back as they were before it: {}.]",
                            message.content.trim_end(),
                            files.join(", ")
                        );
                    }
                }
                // The tool results behind an earlier reply ride along so the tool loop can
                // offer them to `recall`; they are never sent to the model as a replayed turn.
                message.replay = replay;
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
                        content: format!("My answers to your earlier questions: {value}"),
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
