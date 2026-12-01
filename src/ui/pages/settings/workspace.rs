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
        "默认指令",
        "说明回复语言、回答风格和代码偏好，将用于后续请求。",
    );
    changed |= controls::multiline(ui, &mut draft.instructions, "例如：用中文回答，保持简洁。");
    ui.add_space(24.);
    controls::section(
        ui,
        "工作区指令",
        "保存到项目的 .janus/instructions.md，仅在该工作区生效。",
    );
    if let Some(workspace) = workspace {
        ui.add(
            egui::Label::new(RichText::new(workspace.workspace.root.display().to_string()).weak())
                .wrap(),
        );
        changed |= controls::multiline(ui, &mut workspace.text, "项目约定、运行方式、代码风格…");
        if let Some(error) = &workspace.error {
            ui.colored_label(crate::ui::theme::palette(ui.ctx()).error_text(), error);
        }
    } else {
        ui.label(RichText::new("在对话中选择工作区后，可在这里编辑项目指令。").weak());
    }
    ui.add_space(24.);
    controls::section(ui, "执行展示", "");
    changed |= controls::choice(
        ui,
        "思考过程",
        &mut draft.preferences.thinking,
        &[
            (Expansion::Auto, "思考时展开，完成即折叠"),
            (Expansion::Expanded, "默认展开"),
            (Expansion::Collapsed, "默认折叠"),
        ],
    );
    changed |= ui
        .checkbox(
            &mut draft.preferences.tool_details_expanded,
            "默认展开工具详情",
        )
        .changed();
    changed |= ui
        .checkbox(&mut draft.preferences.follow_output, "自动跟随最新输出")
        .changed();
    ui.collapsing("工作区工具", |ui| {
        for &(group, label) in crate::agent::tools::catalog::GROUPS {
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
