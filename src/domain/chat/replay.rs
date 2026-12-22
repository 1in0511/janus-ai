use super::{Chat, Message, Role};
use crate::domain::{
    execution::{StepKind, StepStatus},
    transcript::Replay,
};

impl Chat {
    pub(super) fn replay_message(&self, position: usize, messages: &mut Vec<Message>) -> bool {
        let source = &self.messages[position];
        let traces: Vec<_> = self
            .traces
            .iter()
            .filter(|t| t.message == position)
            .collect();
        let turns: Vec<_> = traces
            .iter()
            .flat_map(|t| &t.steps)
            .filter(|s| {
                s.kind == StepKind::Model
                    && s.status == StepStatus::Completed
                    && s.text_offset.is_some()
                    && s.turn.as_ref().is_some_and(|t| !t.calls.is_empty())
            })
            .collect();
        // A reply edited by hand no longer holds what its turns said where they said it;
        // it goes out as written, without its tool turns.
        let edited = turns.iter().any(|step| {
            let start = step.text_offset.unwrap();
            let text = &step.turn.as_ref().unwrap().text;
            source.content.get(start..start + text.len()) != Some(text.as_str())
        });
        if turns.is_empty() || edited {
            return false;
        }
        let outcomes: std::collections::HashMap<_, _> = traces
            .iter()
            .flat_map(|t| &t.steps)
            .filter(|s| s.kind == StepKind::Tool)
            .map(|s| (s.id.as_str(), s))
            .collect();
        let mut cursor = 0;
        for step in turns {
            let turn = step.turn.as_ref().unwrap();
            let start = step.text_offset.unwrap();
            if start < cursor || !source.content.is_char_boundary(start) {
                continue;
            }
            append_text(messages, &source.content[cursor..start]);
            let results = turn
                .calls
                .iter()
                .map(|call| {
                    let id = format!("{}:{}", step.id.replacen("model:", "tool:", 1), call.index);
                    outcomes
                        .get(id.as_str())
                        .filter(|s| {
                            s.result_confirmed
                                && matches!(s.status, StepStatus::Completed | StepStatus::Failed)
                        })
                        .map(|s| {
                            use crate::domain::transcript::{
                                PICTURE_FOLLOWS, PICTURE_SENT_BEFORE, clipped,
                            };
                            clipped(&s.output).replace(PICTURE_FOLLOWS, PICTURE_SENT_BEFORE)
                        })
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| crate::domain::transcript::unconfirmed(None))
                })
                .collect();
            messages.push(Message {
                replay: Some(Replay {
                    turn: turn.clone(),
                    results,
                }),
                attachments: Vec::new(),
                role: Role::Assistant,
                content: turn.text.clone(),
                reasoning_content: turn.reasoning.clone(),
            });
            cursor = start
                .saturating_add(turn.text.len())
                .min(source.content.len());
            while !source.content.is_char_boundary(cursor) {
                cursor -= 1;
            }
        }
        let before = messages.len();
        append_text(messages, &source.content[cursor..]);
        if messages.len() > before {
            messages.last_mut().unwrap().reasoning_content = source.reasoning_content.clone();
        }
        true
    }
}

fn append_text(messages: &mut Vec<Message>, text: &str) {
    if !text.trim().is_empty() {
        messages.push(Message {
            replay: None,
            attachments: Vec::new(),
            role: Role::Assistant,
            content: text.into(),
            reasoning_content: None,
        });
    }
}
