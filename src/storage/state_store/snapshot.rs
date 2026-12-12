use crate::domain::{Chat, CommandInvocation, Message, ReplyVersions, execution::Step};
use std::collections::BTreeMap;

pub(super) struct ChatUpdate {
    pub metadata: Chat,
    pub messages: Vec<(usize, Message)>,
    pub commands: Vec<(usize, Option<CommandInvocation>)>,
    pub versions: Vec<(usize, Option<ReplyVersions>)>,
    pub message_count: usize,
    pub traces: Vec<TraceUpdate>,
    pub trace_count: usize,
}

pub(super) struct TraceUpdate {
    pub position: usize,
    pub message: usize,
    pub request: u64,
    pub steps: Vec<(usize, Step)>,
    pub step_count: usize,
}

fn positions(changes: &BTreeMap<usize, u64>, since: Option<u64>, count: usize) -> Vec<usize> {
    match since {
        None => (0..count).collect(),
        Some(since) => changes
            .iter()
            .filter(|(position, revision)| **position < count && **revision > since)
            .map(|(position, _)| *position)
            .collect(),
    }
}

impl ChatUpdate {
    pub(super) fn capture(chat: &Chat, since: Option<u64>) -> Self {
        let mut metadata = Chat::new(chat.id);
        metadata.title.clone_from(&chat.title);
        metadata.updated_at = chat.updated_at;
        metadata.draft.clone_from(&chat.draft);
        metadata
            .draft_attachments
            .clone_from(&chat.draft_attachments);
        metadata.workspace.clone_from(&chat.workspace);
        metadata.pinned = chat.pinned;
        metadata.title_generated = chat.title_generated;
        metadata.instructions.clone_from(&chat.instructions);
        metadata.context_usage.clone_from(&chat.context_usage);
        let changed = positions(&chat.revisions.messages, since, chat.messages.len());
        let commands = changed
            .iter()
            .map(|position| (*position, chat.commands.get(position).cloned()))
            .collect();
        let versions = changed
            .iter()
            .map(|position| (*position, chat.versions.get(position).cloned()))
            .collect();
        let messages = changed
            .into_iter()
            .map(|position| (position, chat.messages[position].clone()))
            .collect();
        let traces = chat
            .traces
            .iter()
            .enumerate()
            .filter_map(|(position, trace)| {
                let revision = chat.revisions.traces.get(&position);
                if since.is_some_and(|since| revision.is_none_or(|r| r.version <= since)) {
                    return None;
                }
                let steps = if let Some(since) = since {
                    positions(&revision.unwrap().steps, Some(since), trace.steps.len())
                } else {
                    (0..trace.steps.len()).collect()
                };
                Some(TraceUpdate {
                    position,
                    message: trace.message,
                    request: trace.request,
                    steps: steps
                        .into_iter()
                        .map(|index| (index, trace.steps[index].clone()))
                        .collect(),
                    step_count: trace.steps.len(),
                })
            })
            .collect();
        Self {
            metadata,
            messages,
            commands,
            versions,
            message_count: chat.messages.len(),
            traces,
            trace_count: chat.traces.len(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn streaming_snapshots_copy_only_changed_rows_and_keep_truncation_counts() {
        let mut chat = Chat::new(1);
        for _ in 0..100 {
            chat.begin("unchanged history".repeat(100));
        }
        chat.start_trace(1);
        let old = chat.revision();
        chat.append_answer("delta");
        let change = ChatUpdate::capture(&chat, Some(old));
        assert_eq!(change.messages.len(), 1);
        assert_eq!(change.messages[0].0, 199);
        assert_eq!(change.message_count, 200);
        assert!(change.metadata.messages.is_empty());
        assert!(change.traces.is_empty());
        let previous = chat.revision();
        chat.restart_from(0, "edited question").unwrap();
        let shortened = ChatUpdate::capture(&chat, Some(previous));
        assert_eq!(shortened.message_count, 2);
        assert_eq!(shortened.trace_count, 0);
    }

    #[test]
    fn metadata_edits_do_not_snapshot_history_and_step_changes_are_independent() {
        let mut chat = Chat::new(1);
        chat.begin("question".into());
        chat.append_answer(&"large history".repeat(100_000));
        chat.start_trace(1);
        for id in ["first", "second"] {
            chat.update_step(
                1,
                Step::new(
                    id.into(),
                    crate::domain::execution::StepKind::Tool,
                    id.into(),
                ),
            );
        }
        let previous = chat.revision();
        chat.draft = "draft only".into();
        chat.touch();
        let metadata = ChatUpdate::capture(&chat, Some(previous));
        assert!(metadata.messages.is_empty());
        assert!(metadata.traces.is_empty());

        let previous = chat.revision();
        let mut step = chat.traces[0].steps[1].clone();
        step.output = "new output".into();
        chat.update_step(1, step);
        let changed = ChatUpdate::capture(&chat, Some(previous));
        assert!(changed.messages.is_empty());
        assert_eq!(changed.traces.len(), 1);
        assert_eq!(changed.traces[0].steps.len(), 1);
        assert_eq!(changed.traces[0].steps[0].0, 1);
    }
}
