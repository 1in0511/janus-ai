use crate::{
    domain::{
        Message,
        execution::{StepKind, StepStatus, Trace},
    },
    ui::{
        components::{execution_log, message},
        content::PreviewRequest,
        layout::measured::{Measured, sample},
    },
};
use eframe::egui;
use std::{hash::Hash, ops::Range};

enum Part<'a> {
    Text(Range<usize>),
    Actions {
        trace: &'a Trace,
        steps: Range<usize>,
    },
}

fn parts<'a>(text: &str, traces: &[&'a Trace]) -> Vec<Part<'a>> {
    let mut parts = Vec::new();
    let mut cursor = 0;
    let end = traces.last().and_then(|trace| trace.steps.last());
    for trace in traces {
        for (index, step) in trace.steps.iter().enumerate() {
            // A step awaiting its first text position belongs at the start.
            let mut offset = step.text_offset.unwrap_or(0).clamp(cursor, text.len());
            while !text.is_char_boundary(offset) {
                offset -= 1;
            }
            // A step without a line of its own, as most model calls, parts nothing.
            let last = end.is_some_and(|end| std::ptr::eq(end, step));
            if !execution_log::has_row(step, last && text[offset..].trim().is_empty()) {
                continue;
            }
            if !text[cursor..offset].trim().is_empty() {
                parts.push(Part::Text(cursor..offset));
            }
            cursor = offset;
            match parts.last_mut() {
                Some(Part::Actions {
                    trace: previous,
                    steps,
                }) if previous.request == trace.request => steps.end = index + 1,
                _ => parts.push(Part::Actions {
                    trace,
                    steps: index..index + 1,
                }),
            }
        }
    }
    if !text[cursor..].trim().is_empty() {
        parts.push(Part::Text(cursor..text.len()));
    }
    parts
}

pub(super) struct Reply<'a> {
    pub message: &'a Message,
    pub traces: &'a [&'a Trace],
    pub streaming: bool,
    /// Whether the chat ends with it.
    pub latest: bool,
    /// Parts before the last keep the room they were drawn in while out of view. A reply
    /// being written is otherwise laid out whole on every frame, and one that has run
    /// hundreds of commands slowed every frame of its chat while it worked.
    pub cull: bool,
    pub busy: bool,
    /// The reply changed files that can still be put back.
    pub undoable: bool,
    /// The models the reply can be written again with.
    pub models: &'a [String],
    /// Where model prices are looked up.
    pub settings: &'a crate::domain::Settings,
    /// Which of the message's replies this is, when it has had more than one.
    pub versions: Option<message::Versions>,
}

pub(super) fn show(
    ui: &mut egui::Ui,
    reply: Reply<'_>,
    preview: &mut Option<PreviewRequest>,
) -> message::Action {
    let Reply {
        message,
        traces,
        streaming,
        latest,
        cull,
        busy,
        undoable,
        models,
        settings,
        versions,
    } = reply;
    let receiving = traces
        .last()
        .and_then(|trace| trace.steps.last())
        .is_some_and(|step| {
            step.kind == StepKind::Model
                && step.status == StepStatus::Running
                && !step.thinking_active()
        });
    let mut opacity: f32 = 1.;
    let parts = parts(&message.content, traces);
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            ui.add_space(8.);
        }
        let last = index + 1 == parts.len();
        let measured = (cull && !last).then(|| measure(ui, message, part, latest));
        if measured.as_ref().is_some_and(|part| part.skip(ui)) {
            continue;
        }
        match part {
            Part::Text(range) => {
                let response = ui.push_id(("text", range.start), |ui| {
                    message::assistant_text(
                        ui,
                        message::Assistant {
                            text: &message.content[range.clone()],
                            streaming,
                            receiving: receiving && last,
                        },
                        preview,
                    )
                });
                opacity = opacity.min(response.inner);
            }
            Part::Actions { trace, steps } => {
                let place = execution_log::Place { latest, last };
                let steps = &trace.steps[steps.clone()];
                execution_log::show(ui, trace.request, steps, place, preview)
            }
        }
        if let Some(measured) = measured {
            measured.record(ui);
        }
    }
    let ended = traces.last().and_then(|trace| trace.steps.last());
    if !streaming && ended.is_some_and(|step| step.status == StepStatus::Stopped) {
        ui.add_space(6.);
        ui.label(egui::RichText::new(t!("已停止", "Stopped")).weak());
    }
    // A reply that only took steps, as when it was stopped or failed before writing
    // anything, still needs its actions: undoing what it changed above all.
    let shown = !message.content.trim().is_empty()
        || traces.iter().any(|trace| !trace.steps.is_empty())
        || versions.is_some();
    if !streaming && shown {
        // The last model step names what wrote the reply; older chats did not record it.
        let model = traces
            .iter()
            .rev()
            .flat_map(|trace| trace.steps.iter().rev())
            .find_map(|step| step.model.as_deref())
            .map(|name| message::ReplyModel {
                name,
                choices: models,
            });
        let spend = spend(traces, settings);
        let written = written(traces);
        ui.push_id("reply-actions", |ui| {
            message::assistant_actions(
                ui,
                &message.content,
                model,
                spend,
                written,
                versions,
                busy,
                undoable,
                opacity,
            )
        })
        .inner
    } else {
        message::Action::None
    }
}

fn measure(ui: &egui::Ui, message: &Message, part: &Part<'_>, latest: bool) -> Measured {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    latest.hash(&mut hash);
    let key = match part {
        Part::Text(range) => {
            sample(&message.content[range.clone()], &mut hash);
            ui.id().with(("text-height", range.start))
        }
        Part::Actions { trace, steps } => {
            execution_log::sample(&trace.steps[steps.clone()], &mut hash);
            ui.id().with(("actions-height", trace.request, steps.start))
        }
    };
    Measured::new(ui, key, hash)
}

/// The tokens the reply's model calls used, and what they cost when every model's
/// price is known.
fn spend(traces: &[&Trace], settings: &crate::domain::Settings) -> Option<message::Spend> {
    crate::domain::execution::spend(traces.iter().flat_map(|trace| &trace.steps), |model| {
        settings.model_price(model)
    })
    .map(|(usage, cost)| message::Spend { usage, cost })
}

/// When the reply was started, and the time its requests took: a reply continued later
/// counts each request's own time, and undoing its changes counts for nothing.
fn written(traces: &[&Trace]) -> Option<message::Written> {
    let mut at: Option<u64> = None;
    let mut took = 0;
    for trace in traces {
        let mut steps = trace
            .steps
            .iter()
            .filter(|step| step.started_at > 0 && !step.id.starts_with(crate::domain::UNDO_STEP))
            .peekable();
        let Some(first) = steps.peek() else {
            continue;
        };
        let mut started = first.started_at;
        let mut finished = started;
        for step in steps {
            started = started.min(step.started_at);
            finished = finished.max(step.finished_at.unwrap_or(step.started_at));
        }
        at = Some(at.map_or(started, |at| at.min(started)));
        took += finished - started;
    }
    at.map(|at| message::Written { at, took })
}

#[cfg(test)]
mod tests;
