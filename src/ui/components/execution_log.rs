mod details;
mod diff_preview;
mod files;
pub(crate) use files::{FileAsk, take_file_ask};
mod row;
pub(crate) use row::has_row;

use crate::{
    domain::execution::{Step, StepKind, StepStatus},
    ui::{
        atoms::{self, TooltipExt},
        content,
        layout::measured::Measured,
        theme,
    },
};
use eframe::egui;
use std::hash::{Hash, Hasher};

/// The rows of a run that stay in view as it gets longer; those before them are a line.
const LATEST: usize = 8;
/// So many rows before them are shown all the same: a line in their place saves nothing.
const FEW: usize = 3;

/// Where a run of steps stands in its chat.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Place {
    /// In the reply the chat ends with. Runs of the replies before it are one line each,
    /// until the reader opens them.
    pub latest: bool,
    /// Nothing follows it yet, so a model call still running is what the reader waits for.
    pub last: bool,
}

/// What tells steps apart from what they were when their height was measured.
pub(crate) fn sample(steps: &[Step], hash: &mut impl Hasher) {
    steps.len().hash(hash);
    for step in steps {
        step.text_offset.hash(hash);
        step.status.hash(hash);
        step.finished_at.hash(hash);
        step.detail.len().hash(hash);
        step.output.len().hash(hash);
        step.thinking.len().hash(hash);
    }
}

fn summary(steps: &[Step]) -> String {
    let tools = || steps.iter().filter(|step| step.kind == StepKind::Tool);
    let count = tools().count();
    let failed = steps
        .iter()
        .filter(|step| step.status == StepStatus::Failed)
        .count();
    // A tool stopped before it finished; a reply stopped says so below it.
    let stopped = tools()
        .filter(|step| step.status == StepStatus::Stopped)
        .count();
    let mut label = if count == 1 {
        t!("1 次工具调用", "1 tool call").to_owned()
    } else {
        tf!("{count} 次工具调用", "{count} tool calls")
    };
    if failed > 0 {
        label.push_str(&tf!(" · {failed} 项失败", " · {failed} failed"));
    }
    if stopped > 0 {
        label.push_str(&tf!(" · {stopped} 项已停止", " · {stopped} stopped"));
    }
    if failed + stopped == 0 && steps.iter().any(|step| step.status == StepStatus::Running) {
        label.push_str(t!(" · 执行中", " · running"));
    }
    label
}

/// The line of a step that is waited for, which says for what.
fn show_awaited(ui: &mut egui::Ui, step: &Step) {
    let row = row::describe(ui, step);
    ui.push_id("awaited", |ui| {
        atoms::tool_row(
            ui,
            atoms::ToolRow {
                icon: row.icon,
                label: &row.label,
                chip: "",
                mono: false,
                note: row.note,
                open: false,
                running: true,
                failed: false,
                stopped: false,
            },
        )
    });
}

fn show_step(
    ui: &mut egui::Ui,
    step: &Step,
    awaited: bool,
    preview: &mut Option<content::PreviewRequest>,
) {
    let awaited = row::is_awaited(step, awaited);
    if let Some(thinking) = row::thinking(step) {
        super::thinking::show(ui, step, thinking, preview);
        // Thought through, but nothing of what comes of it is there yet.
        if awaited && !step.thinking_active() {
            show_awaited(ui, step);
        }
        return;
    }
    if awaited {
        return show_awaited(ui, step);
    }
    let id = ui.id().with("tool-details");
    let mut open = ui
        .data(|data| data.get_temp::<bool>(id))
        .unwrap_or_else(|| theme::preferences(ui.ctx()).tool_details_expanded);
    let row = row::describe(ui, step);
    let response = atoms::tool_row(
        ui,
        atoms::ToolRow {
            icon: row.icon,
            label: &row.label,
            chip: &row.chip,
            mono: row.mono,
            note: row.note,
            open,
            running: step.status == StepStatus::Running,
            failed: step.status == StepStatus::Failed,
            stopped: step.status == StepStatus::Stopped,
        },
    )
    .tooltip(tf!(
        "{}\n{}\n耗时 {:.1} 秒",
        "{}\n{}\nTook {:.1} s",
        step.title,
        step.detail,
        step.elapsed_ms() as f64 / 1000.
    ));
    if response.clicked() {
        open = !open;
        ui.data_mut(|data| data.insert_temp(id, open));
    }
    let openness = atoms::openness_with_duration(ui, id, open, 0.3);
    let mut detail_preview = None;
    atoms::animated_body(ui, id, openness, open, |ui| {
        details::show(ui, step, &mut detail_preview)
    });
    if open
        && openness >= 1.
        && let Some(detail_preview) = detail_preview
    {
        *preview = Some(detail_preview);
    }
    if !open && openness <= 0. && step.status == StepStatus::Running {
        let arguments: serde_json::Value =
            serde_json::from_str(&step.arguments).unwrap_or_default();
        if arguments.get("command").is_some() {
            let output: serde_json::Value = serde_json::from_str(&step.output).unwrap_or_default();
            // Persistent processes are shown in the live terminals section, where
            // snapshots keep updating even after start_process returns.
            if output.get("session_id").is_none()
                // Saved chats keep the detail in the language it was written in.
                && !["模型正在生成参数", "The model is generating parameters"]
                    .contains(&step.detail.as_str())
            {
                super::command_output::live(
                    ui,
                    output
                        .get("stdout")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default(),
                    output
                        .get("stderr")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default(),
                    step.elapsed_ms(),
                    output
                        .get("truncated")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false),
                );
            }
        }
    }
}

pub(crate) fn show(
    ui: &mut egui::Ui,
    request: u64,
    steps: &[Step],
    place: Place,
    preview: &mut Option<content::PreviewRequest>,
) {
    let Some(first) = steps.first() else {
        return;
    };
    let awaited = |index: usize| place.last && index + 1 == steps.len();
    let rows: Vec<(usize, &Step)> = steps
        .iter()
        .enumerate()
        .filter(|&(index, step)| row::has_row(step, awaited(index)))
        .collect();
    // A single call is its own line, with nothing above it that says so.
    let calls = steps.iter().filter(|step| step.kind == StepKind::Tool);
    let headed = calls.count() > 1;
    ui.push_id(("tool-run", request, &first.id), |ui| {
        ui.spacing_mut().item_spacing.y = 0.;
        // What the reader chose, if anything: every row or none.
        let id = ui.id().with("run-open");
        let mut chosen = ui.data(|data| data.get_temp::<bool>(id));
        let detailed = theme::preferences(ui.ctx()).tool_details_expanded;
        let open = !headed || chosen.unwrap_or(place.latest || detailed);
        // Without a choice it closes at once as the next message is sent: closing before
        // the reader's eyes when they scroll back to it would move what they look at.
        let moving = id.with((place.latest, chosen.is_some()));
        let openness = atoms::openness_with_duration(ui, moving, open, 0.3);
        if headed && atoms::tool_group_header(ui, &summary(steps), open, openness).clicked() {
            chosen = Some(!open);
        }
        let earlier = match chosen.is_none() && !detailed && rows.len() > LATEST + FEW {
            true => rows.len() - LATEST,
            false => 0,
        };
        let mut run_preview = None;
        let live = steps.iter().any(|step| step.status == StepStatus::Running);
        atoms::animated_body(ui, id, openness, open, |ui| {
            if earlier > 0 {
                let label = tf!("前面还有 {earlier} 步", "{earlier} earlier steps");
                if atoms::tool_group_header(ui, &label, false, 0.).clicked() {
                    chosen = Some(true);
                }
            }
            for &(index, step) in &rows[earlier..] {
                ui.push_id((request, &step.id), |ui| {
                    // In a run of hundreds, those out of view only keep their room.
                    let measured = (rows.len() > 30).then(|| {
                        let mut hash = std::collections::hash_map::DefaultHasher::new();
                        sample(std::slice::from_ref(step), &mut hash);
                        Measured::new(ui, ui.id().with("row-height"), hash)
                    });
                    if measured.as_ref().is_some_and(|row| row.skip(ui)) {
                        return;
                    }
                    let opacity = atoms::appearance(ui, ui.id(), live, 0.3, 0.);
                    ui.multiply_opacity(opacity);
                    ui.with_visual_transform(
                        egui::emath::TSTransform::from_translation(egui::vec2(
                            0.,
                            (1. - opacity) * 4.,
                        )),
                        |ui| show_step(ui, step, awaited(index), &mut run_preview),
                    );
                    if let Some(measured) = measured {
                        measured.record(ui);
                    }
                });
            }
        });
        if open
            && openness >= 1.
            && let Some(run_preview) = run_preview
        {
            *preview = Some(run_preview);
        }
        if headed {
            files::show(ui, steps, preview);
        }
        if let Some(chosen) = chosen {
            ui.data_mut(|data| data.insert_temp(id, chosen));
        }
    });
}

#[cfg(test)]
mod tests;
