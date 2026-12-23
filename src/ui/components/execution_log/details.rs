use crate::{
    domain::{
        execution::{Step, StepStatus},
        transcript::answered,
    },
    ui::{
        content,
        theme::{self, trace_body_font_size},
    },
};
use eframe::egui::{self, Color32, FontId, Frame, Margin, RichText, Stroke};
use serde_json::Value;

fn log_text(ui: &mut egui::Ui, text: &str, error: bool) {
    let color = if error {
        theme::palette(ui.ctx()).error_text()
    } else if theme::palette(ui.ctx()).customized {
        theme::palette(ui.ctx()).muted
    } else {
        Color32::from_gray(110)
    };
    ui.add(
        egui::Label::new(
            RichText::new(text)
                .monospace()
                .size(trace_body_font_size(ui.ctx()) - 1.)
                .color(color),
        )
        .wrap()
        .selectable(true),
    );
}

fn output(
    ui: &mut egui::Ui,
    step: &Step,
    path: Option<&str>,
    preview: &mut Option<content::PreviewRequest>,
) {
    let value: Value = serde_json::from_str(&step.output).unwrap_or(Value::Null);
    if value.get("stdout").is_some() || value.get("stderr").is_some() {
        for key in ["stdout", "stderr"] {
            if let Some(text) = value
                .get(key)
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
            {
                log_text(
                    ui,
                    &super::super::command_output::normalize(text),
                    step.status == StepStatus::Failed && key == "stderr",
                );
            }
        }
        if value.get("truncated").and_then(Value::as_bool) == Some(true) {
            ui.weak(t!("输出过长，已截断显示", "Output too long; truncated."));
        }
        let created: Vec<&str> = value
            .get("files_created")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        if !created.is_empty() {
            ui.weak(tf!(
                "新建的文件（撤销时保留）：{}",
                "Files it created (kept on undo): {}",
                created.join(", ")
            ));
        }
        if value.get("changes_unrecorded").and_then(Value::as_bool) == Some(true)
            && step.status != StepStatus::Running
        {
            ui.weak(if value.get("running").and_then(Value::as_bool) == Some(true) {
                t!(
                    "这条命令在运行中被停止，它改动的文件没有记录，撤销时不会还原",
                    "This command was stopped while it ran, so the files it changed were not recorded and undo leaves them"
                )
            } else {
                t!(
                    "没能记录这条命令改动的文件（与另一条命令同时运行、工作区太大、读取太慢或没有 Git），撤销时不会还原",
                    "The files this command changed could not be recorded (another command ran beside it, or the workspace is too large or slow to read, or Git is missing), so undo leaves them"
                )
            });
        }
        if let Some(error) = value.get("error").and_then(Value::as_str) {
            log_text(ui, error, true);
        }
    } else {
        content::parameters(ui, &step.output, path, preview);
    }
}

fn file_changes(ui: &mut egui::Ui, step: &Step, preview: &mut Option<content::PreviewRequest>) {
    for (index, change) in step.change.iter().chain(&step.changes).enumerate() {
        ui.push_id(("file-change", index), |ui| {
            content::file_change(ui, change, preview)
        });
    }
}

pub(super) fn show(ui: &mut egui::Ui, step: &Step, preview: &mut Option<content::PreviewRequest>) {
    let response = Frame::NONE
        .inner_margin(Margin {
            left: 24,
            right: 0,
            top: 2,
            bottom: 4,
        })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 3.;
            ui.style_mut().override_font_id =
                Some(FontId::proportional(trace_body_font_size(ui.ctx()) - 1.));
            let colors = theme::palette(ui.ctx());
            ui.visuals_mut().override_text_color = Some(if colors.customized {
                colors.text
            } else {
                Color32::from_gray(110)
            });
            let elapsed = step.elapsed_ms();
            let duration = if elapsed < 1000 {
                format!("{elapsed} ms")
            } else {
                format!("{:.1} s", elapsed as f64 / 1000.)
            };
            let status = if step.detail.is_empty() {
                step.title.as_str()
            } else {
                step.detail.as_str()
            };
            ui.add(
                egui::Label::new(
                    RichText::new(format!("{status} · {duration}"))
                        .size(trace_body_font_size(ui.ctx()) - 1.)
                        .color(if step.status == StepStatus::Failed {
                            colors.error_text()
                        } else if colors.customized {
                            colors.muted
                        } else {
                            Color32::from_gray(140)
                        }),
                )
                .wrap(),
            );
            let arguments: Value = serde_json::from_str(&step.arguments).unwrap_or(Value::Null);
            let path = arguments.get("path").and_then(Value::as_str);
            let command = arguments.get("command").and_then(Value::as_str);
            let changed = step.change.is_some() || !step.changes.is_empty();
            // Each question of a call with the user's answer to it.
            let answered = arguments
                .get("questions")
                .filter(|_| command.is_none() && !changed)
                .and_then(|_| answered(&arguments, &serde_json::from_str(&step.output).ok()?));
            if let Some(command) = command {
                if let Some(directory) = arguments.get("working_directory").and_then(Value::as_str)
                {
                    ui.weak(tf!(
                        "工作目录：{directory}",
                        "Working directory: {directory}"
                    ));
                }
                log_text(ui, command, false);
            } else if changed {
                file_changes(ui, step, preview);
            } else if let Some(answered) = &answered {
                ui.push_id("answered", |ui| {
                    content::parameters(ui, &answered.to_string(), None, preview)
                });
            } else if !step.arguments.is_empty() {
                ui.push_id("parameters", |ui| {
                    content::parameters(ui, &step.arguments, path, preview)
                });
            }
            if !step.output.is_empty()
                && answered.is_none()
                && (command.is_some() || !changed || step.status == StepStatus::Failed)
            {
                ui.push_id("result", |ui| output(ui, step, path, preview));
            }
            // The files a command changed follow what it printed.
            if command.is_some() && changed {
                file_changes(ui, step, preview);
            }
        });
    let rect = response.response.rect;
    ui.painter().vline(
        rect.left() + 8.,
        rect.y_range(),
        Stroke::new(1.0_f32, theme::palette(ui.ctx()).border),
    );
}
