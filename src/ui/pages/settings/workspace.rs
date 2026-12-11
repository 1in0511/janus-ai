use super::{WorkspaceInstructions, controls};
use crate::domain::{Settings, settings::Expansion};
use eframe::egui::{self, RichText};

pub(super) fn show(
    ui: &mut egui::Ui,
    draft: &mut Settings,
    workspace: Option<&mut WorkspaceInstructions>,
) -> bool {
    let mut changed = false;
    controls::section(
        ui,
        t!("默认指令", "Default instructions"),
        t!(
            "说明回复语言、回答风格和代码偏好，将用于后续请求。",
            "Describe your preferred reply language, style and coding habits. Used in later requests."
        ),
    );
    changed |= controls::multiline(
        ui,
        &mut draft.instructions,
        t!(
            "例如：用中文回答，保持简洁。",
            "E.g. Answer in English and keep it brief."
        ),
    );
    ui.add_space(24.);
    controls::section(
        ui,
        t!("工作区指令", "Workspace instructions"),
        t!(
            "保存到项目的 .janus/instructions.md，仅在该工作区生效。",
            "Saved to .janus/instructions.md in the project. Applies to this workspace only."
        ),
    );
    if let Some(workspace) = workspace {
        ui.add(
            egui::Label::new(RichText::new(workspace.workspace.root.display().to_string()).weak())
                .wrap(),
        );
        changed |= controls::multiline(
            ui,
            &mut workspace.text,
            t!(
                "项目约定、运行方式、代码风格…",
                "Project conventions, how to run it, code style…"
            ),
        );
        if let Some(error) = &workspace.error {
            ui.colored_label(crate::ui::theme::palette(ui.ctx()).error_text(), error);
        }
    } else {
        ui.label(
            RichText::new(t!(
                "在对话中选择工作区后，可在这里编辑项目指令。",
                "Select a workspace in a chat to edit its project instructions here."
            ))
            .weak(),
        );
    }
    ui.add_space(24.);
    controls::section(ui, t!("执行展示", "Execution display"), "");
    changed |= controls::choice(
        ui,
        t!("思考过程", "Thinking"),
        &mut draft.preferences.thinking,
        &[
            (
                Expansion::Auto,
                t!(
                    "思考时展开，完成即折叠",
                    "Expand while thinking, collapse when done"
                ),
            ),
            (Expansion::Expanded, t!("默认展开", "Expanded by default")),
            (Expansion::Collapsed, t!("默认折叠", "Collapsed by default")),
        ],
    );
    changed |= ui
        .checkbox(
            &mut draft.preferences.tool_details_expanded,
            t!("默认展开工具详情", "Expand tool details by default"),
        )
        .changed();
    changed |= ui
        .checkbox(
            &mut draft.preferences.follow_output,
            t!("自动跟随最新输出", "Follow the latest output"),
        )
        .changed();
    ui.collapsing(t!("工作区工具", "Workspace tools"), |ui| {
        for (group, label) in crate::agent::tools::catalog::groups() {
            let mut enabled = !draft.disabled_tool_groups.contains(group);
            if ui.checkbox(&mut enabled, label).changed() {
                let disabled = &mut draft.disabled_tool_groups;
                if enabled {
                    disabled.remove(group);
                } else {
                    disabled.insert(group.into());
                }
                changed = true;
            }
        }
    });
    changed
}
