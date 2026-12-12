use crate::{
    domain::{
        Message,
        execution::{StepKind, StepStatus, Trace},
    },
    ui::{
        components::{execution_log, message},
        content::PreviewRequest,
    },
};
use eframe::egui;
use std::ops::Range;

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
    for trace in traces {
        for (index, step) in trace.steps.iter().enumerate() {
            // A step awaiting its first text position belongs at the start.
            let mut offset = step.text_offset.unwrap_or(0).clamp(cursor, text.len());
            while !text.is_char_boundary(offset) {
                offset -= 1;
            }
            if !text[cursor..offset].trim().is_empty() {
                parts.push(Part::Text(cursor..offset));
            }
            cursor = offset;
            match parts.last_mut() {
                Some(Part::Actions {
                    trace: previous,
                    steps,
                }) if previous.request == trace.request && steps.end == index => {
                    steps.end += 1;
                }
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
        match part {
            Part::Text(range) => {
                let response = ui.push_id(("text", range.start), |ui| {
                    message::assistant_text(
                        ui,
                        message::Assistant {
                            text: &message.content[range.clone()],
                            streaming,
                            receiving: receiving && index + 1 == parts.len(),
                        },
                        preview,
                    )
                });
                opacity = opacity.min(response.inner);
            }
            Part::Actions { trace, steps } => {
                execution_log::show(ui, trace.request, &trace.steps[steps.clone()], preview)
            }
        }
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
        ui.push_id("reply-actions", |ui| {
            message::assistant_actions(
                ui,
                &message.content,
                model,
                spend,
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

/// The tokens the reply's model calls used, and what they cost when every model's
/// price is known.
fn spend(traces: &[&Trace], settings: &crate::domain::Settings) -> Option<message::Spend> {
    crate::domain::execution::spend(traces.iter().flat_map(|trace| &trace.steps), |model| {
        settings.model_price(model)
    })
    .map(|(usage, cost)| message::Spend { usage, cost })
}

#[cfg(test)]
mod tests;
