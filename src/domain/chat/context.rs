use super::{Chat, Message, Role};
use crate::domain::{
    SYSTEM,
    execution::{Step, StepKind, StepStatus},
    transcript::{
        PICTURE_FOLLOWS, PICTURE_SENT_BEFORE, RecordedCall, RecordedTurn, Replay, unconfirmed,
    },
};
use std::collections::{HashMap, HashSet};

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
    /// The reply at `position` as it came about: a message for each round of tool calls,
    /// with their full results, then what it said after the last of them. A part of it
    /// that the output limit cut off, and that work followed, is a round without calls.
    fn worked_reply(&self, position: usize) -> Vec<Message> {
        let content = self.messages[position].content.as_str();
        let traces = || self.traces.iter().filter(|trace| trace.message == position);
        let recorded = |step: &Step| step.kind == StepKind::Model && step.turn.is_some();
        // A reply edited by hand no longer holds what its rounds said where they said it:
        // it goes out as the user left it, and its rounds without words of their own.
        let edited = traces()
            .flat_map(|trace| &trace.steps)
            .filter(|step| recorded(step))
            .any(|step| match (step.text_offset, &step.turn) {
                (Some(start), Some(turn)) => {
                    content.get(start..start + turn.text.len()) != Some(turn.text.as_str())
                }
                _ => false,
            });
        let ended = traces()
            .flat_map(|trace| &trace.steps)
            .rfind(|step| recorded(step));
        let mut rounds = Vec::new();
        let mut cursor = 0;
        for trace in traces() {
            // A tool step's id is its model step's with `model:` turned into `tool:`,
            // followed by the call's index.
            let of_model = |step: &Step| step.id.replacen("model:", "tool:", 1);
            let steps = || {
                trace
                    .steps
                    .iter()
                    .filter(|step| !step.id.starts_with(super::undo::UNDO_STEP))
            };
            let tools: HashMap<&str, &Step> = steps()
                .filter(|step| step.kind == StepKind::Tool)
                .map(|step| (step.id.as_str(), step))
                .collect();
            let mut claimed: HashSet<&str> = HashSet::new();
            let mut loose: Vec<&Step> = Vec::new();
            for step in steps().filter(|step| recorded(step)) {
                for call in step.turn.iter().flat_map(|turn| &turn.calls) {
                    let id = format!("{}:{}", of_model(step), call.index);
                    claimed.extend(tools.get_key_value(id.as_str()).map(|(id, _)| *id));
                }
            }
            for step in steps() {
                if step.kind == StepKind::Tool {
                    // From before rounds were recorded.
                    if !claimed.contains(step.id.as_str()) && !step.output.is_empty() {
                        loose.push(step);
                    }
                    continue;
                }
                let Some(turn) = step.turn.as_ref().filter(|_| recorded(step)) else {
                    continue;
                };
                let last = ended.is_some_and(|last| std::ptr::eq(last, step));
                if turn.calls.is_empty() && (last || edited) {
                    continue;
                }
                rounds.extend(unrecorded_round(&std::mem::take(&mut loose)));
                let results = turn
                    .calls
                    .iter()
                    .map(|call| {
                        let id = format!("{}:{}", of_model(step), call.index);
                        tools
                            .get(id.as_str())
                            .map_or_else(|| unconfirmed(None), |s| result(s))
                    })
                    .collect();
                let mut turn = turn.clone();
                if edited {
                    turn = RecordedTurn {
                        origin: None,
                        text: String::new(),
                        output: Vec::new(),
                        reasoning: None,
                        note: None,
                        ..turn
                    };
                } else if let Some(start) = step.text_offset {
                    cursor = cursor.max(start + turn.text.len());
                }
                rounds.push(Replay { turn, results });
            }
            rounds.extend(unrecorded_round(&loose));
        }
        let rest = content.get(cursor..).unwrap_or(content).trim_start();
        let mut messages: Vec<Message> = rounds
            .into_iter()
            .map(|replay| Message {
                replay: Some(replay),
                ..Message::text(Role::Assistant, "")
            })
            .collect();
        if rest.is_empty() && messages.is_empty() {
            return messages;
        }
        messages.push(Message::text(Role::Assistant, self.marked(position, rest)));
        messages
    }

    /// `text`, what the reply at `position` said last, marked when it is not a finished
    /// answer, or when the user has undone what it did.
    fn marked(&self, position: usize, text: &str) -> String {
        let stopped = self.stopped(position);
        let cut_off = !stopped && self.cut_off(position);
        let mut text = if text.is_empty() {
            match (stopped, cut_off) {
                (true, _) => STOPPED_REPLY,
                (_, true) => LIMITED_REPLY,
                _ => UNFINISHED_REPLY,
            }
            .to_owned()
        } else if stopped || self.failed(position) {
            let mark = match (stopped, cut_off) {
                (true, _) => STOPPED_REPLY,
                (_, true) => LIMITED_REPLY,
                _ => FAILED_REPLY,
            };
            format!("{}\n\n{mark}", text.trim_end())
        } else {
            text.to_owned()
        };
        if let Some(files) = self
            .undone_files(position)
            .filter(|files| !files.is_empty())
        {
            text = format!(
                "{}\n\n[The user then undid the file changes of this request. These files are back as they were before it: {}.]",
                text.trim_end(),
                files.join(", ")
            );
        }
        text
    }

    /// A workspace chat, for the tool loop, which builds its own frames from it: every
    /// request, with the files that went with it, every round of tool calls with its
    /// full results, and every reply.
    fn worked(&self) -> Vec<Message> {
        let last = self.messages.iter().rposition(|m| m.role == Role::User);
        let mut messages = Vec::new();
        for (index, message) in self.messages.iter().enumerate() {
            if message.role == Role::Assistant {
                messages.extend(self.worked_reply(index));
                continue;
            }
            // A request of attachments alone, or of a saved prompt with nothing typed
            // beside it, still pairs with its reply.
            let command = self.commands.get(&index);
            let empty =
                message.content.is_empty() && message.attachments.is_empty() && command.is_none();
            if message.role == Role::System || empty && Some(index) != last {
                continue;
            }
            let mut attachments = message.attachments.clone();
            if Some(index) != last {
                // An earlier request's files are named, and their text can be recalled;
                // they are not sent again.
                attachments.iter_mut().for_each(|file| file.data = None);
            }
            messages.push(Message {
                attachments,
                ..Message::text(
                    Role::User,
                    command.map_or_else(
                        || message.content.clone(),
                        |command| command.expand(&message.content),
                    ),
                )
            });
            if Some(index) == last {
                break;
            }
        }
        messages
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
            messages.extend(self.worked());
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
                if let Some(content) =
                    crate::domain::transcript::answers_note(&step.arguments, &step.output)
                {
                    messages.push(Message {
                        replay: None,
                        attachments: Vec::new(),
                        reasoning_content: None,
                        role: Role::User,
                        content,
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

/// What a tool step returned. One closed without a confirmed result (stopped, or
/// interrupted by quitting) holds at most its last progress, not the tool's result.
fn result(step: &Step) -> String {
    let interrupted =
        !step.result_confirmed && matches!(step.status, StepStatus::Stopped | StepStatus::Failed);
    if interrupted || step.output.is_empty() {
        unconfirmed(Some(&step.output))
    } else {
        step.output.replace(PICTURE_FOLLOWS, PICTURE_SENT_BEFORE)
    }
}

/// Tool steps from before rounds were recorded, as one round. Its calls have no ids of
/// their service: it can be read and searched, but not sent as it was.
fn unrecorded_round(steps: &[&Step]) -> Option<Replay> {
    (!steps.is_empty()).then(|| Replay {
        turn: RecordedTurn {
            origin: None,
            text: String::new(),
            calls: steps
                .iter()
                .enumerate()
                .map(|(index, step)| RecordedCall {
                    index: index as u64,
                    id: String::new(),
                    name: step.title.clone(),
                    arguments: step.arguments.clone(),
                })
                .collect(),
            output: Vec::new(),
            reasoning: None,
            note: None,
        },
        results: steps.iter().map(|step| result(step)).collect(),
    })
}
