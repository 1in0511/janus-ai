mod details;
mod diff_preview;
mod files;
pub(crate) use files::{FileAsk, take_file_ask};
mod row;

use crate::{
    domain::execution::{Step, StepKind, StepStatus},
    ui::{
        atoms::{self, TooltipExt},
        content,
    },
};
use eframe::egui;

fn summary(steps: &[Step]) -> String {
    let tools = steps
        .iter()
        .filter(|step| step.kind == StepKind::Tool)
        .count();
    let models = steps
        .iter()
        .filter(|step| step.kind == StepKind::Model)
        .count();
    let failed = steps
        .iter()
        .filter(|step| step.status == StepStatus::Failed)
        .count();
    // A tool stopped before it finished; a reply stopped says so below it.
    let stopped = steps
        .iter()
        .filter(|step| step.kind == StepKind::Tool && step.status == StepStatus::Stopped)
        .count();
    let mut counts = Vec::new();
    if tools > 0 {
        counts.push(if tools == 1 {
            t!("1 次工具调用", "1 tool call").to_owned()
        } else {
            tf!("{tools} 次工具调用", "{tools} tool calls")
        });
    }
    if models > 0 {
        counts.push(if models == 1 {
            t!("1 次模型响应", "1 model response").to_owned()
        } else {
            tf!("{models} 次模型响应", "{models} model responses")
        });
    }
    let mut label = counts.join(t!("，", ", "));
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

fn show_step(ui: &mut egui::Ui, step: &Step, preview: &mut Option<content::PreviewRequest>) {
    let thinking = if step.thinking.is_empty() {
        step.reasoning_content.as_deref()
    } else {
        Some(step.thinking.as_str())
    }
    .filter(|text| !text.trim().is_empty());
    if let Some(thinking) = thinking {
        super::thinking::show(ui, step, thinking, preview);
        return;
    }
    let id = ui.id().with("tool-details");
    let mut open = ui
        .data(|data| data.get_temp::<bool>(id))
        .unwrap_or_else(|| crate::ui::theme::preferences(ui.ctx()).tool_details_expanded);
    let row = row::describe(step);
    let response = ui
        .scope(|ui| {
            ui.set_width(ui.available_width().min(crate::ui::theme::TOOL_CHIPS_WIDTH));
            atoms::tool_row(
                ui,
                atoms::ToolRow {
                    icon: row.icon,
                    label: &row.label,
                    chip: &row.chip,
                    mono: row.mono,
                    open,
                    running: step.status == StepStatus::Running,
                    failed: step.status == StepStatus::Failed,
                    stopped: step.status == StepStatus::Stopped,
                },
            )
        })
        .inner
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
    preview: &mut Option<content::PreviewRequest>,
) {
    let Some(first) = steps.first() else {
        return;
    };
    ui.push_id(("tool-run", request, &first.id), |ui| {
        ui.spacing_mut().item_spacing.y = 4.;
        let id = ui.id().with("run-open");
        let mut open = ui.data(|data| data.get_temp::<bool>(id).unwrap_or(true));
        let openness = atoms::openness_with_duration(ui, id, open, 0.3);
        if atoms::tool_group_header(ui, &summary(steps), open, openness).clicked() {
            open = !open;
            ui.data_mut(|data| data.insert_temp(id, open));
        }
        let mut run_preview = None;
        let live = steps.iter().any(|step| step.status == StepStatus::Running);
        atoms::animated_body(ui, id, openness, open, |ui| {
            ui.add_space(2.);
            for step in steps {
                ui.push_id((request, &step.id), |ui| {
                    let opacity = atoms::appearance(ui, ui.id(), live, 0.3, 0.);
                    ui.multiply_opacity(opacity);
                    ui.with_visual_transform(
                        egui::emath::TSTransform::from_translation(egui::vec2(
                            0.,
                            (1. - opacity) * 4.,
                        )),
                        |ui| show_step(ui, step, &mut run_preview),
                    );
                });
            }
            files::show(ui, steps, &mut run_preview);
        });
        if open
            && openness >= 1.
            && let Some(run_preview) = run_preview
        {
            *preview = Some(run_preview);
        }
    });
}

#[cfg(test)]
mod tests;
