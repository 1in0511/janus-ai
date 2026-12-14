use crate::domain::{
    Settings,
    settings::{ReasoningEffort, ReasoningProfile},
};
use crate::ui::atoms::{BrandOption, Dropdown, TooltipExt};
use eframe::egui;

pub(crate) struct ModelList<'a> {
    pub selected: &'a str,
    pub models: &'a [String],
    pub loading: bool,
    pub error: Option<&'a str>,
}

#[derive(Default)]
pub(crate) struct Action {
    pub selected: Option<String>,
    pub opened: bool,
    pub reasoning: Option<ReasoningEffort>,
}

pub(crate) fn show(
    ui: &mut egui::Ui,
    list: ModelList<'_>,
    force_open: bool,
    settings: &Settings,
) -> Action {
    let label = if list.selected.is_empty() {
        t!("选择模型", "Select model")
    } else {
        list.selected
    };
    let trigger = BrandOption::model(ui.ctx(), label, list.selected);
    let models: Vec<_> = list.models.iter().map(String::as_str).collect();
    let selected = models.iter().position(|model| *model == list.selected);
    let status = if list.loading {
        t!("加载中…", "Loading…")
    } else if list.error.is_some() {
        t!("加载失败", "Failed to load")
    } else {
        t!("暂无模型", "No models")
    };
    // What to do about a service that lists none, shown on pointing at the message.
    let error = list.error.or((!list.loading).then_some(t!(
        "服务没有列出模型：本地服务要先下载并加载一个模型（Ollama 运行 ollama pull qwen3），或在 设置 → 模型服务 → 高级连接 → 自定义模型 里填写模型名。",
        "The service lists no models: a local one needs a model downloaded and loaded first (for Ollama, ollama pull qwen3), or name one under Settings → Model services → Advanced connection → Custom models."
    )));
    let profile = ReasoningProfile::for_service(settings);
    let mut reasoning = None;
    let action = Dropdown::new("model-picker")
        .direction(egui::AboveOrBelow::Above)
        .force_open(force_open)
        .empty_message(status, error)
        .searchable(t!("搜索模型", "Search models"))
        .show_with_footer(
            ui,
            &trigger,
            selected,
            |ui| {
                models
                    .iter()
                    .map(|model| BrandOption::model(ui.ctx(), model, model))
                    .collect()
            },
            if profile.is_some() { 76. } else { 0. },
            |ui| {
                if let Some(profile) = &profile {
                    ui.add_space(10.);
                    let effort = profile.selected(settings);
                    ui.horizontal(|ui| {
                        ui.weak(t!("思考强度", "Thinking effort"));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                egui::RichText::new(profile.display_label(effort, settings))
                                    .monospace(),
                            );
                        });
                    });
                    let mut position = profile
                        .levels
                        .iter()
                        .position(|level| *level == effort)
                        .unwrap_or(0) as f32;
                    let response =
                        crate::ui::atoms::energy_slider(ui, &mut position, profile.levels.len());
                    response.clone().tooltip(
                        profile
                            .levels
                            .iter()
                            .map(|effort| {
                                format!(
                                    "{}: {}",
                                    profile.field(*effort),
                                    profile.value_label(*effort, settings)
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n"),
                    );
                    if response.changed() {
                        reasoning = profile.levels.get(position.round() as usize).copied();
                    }
                    ui.horizontal(|ui| {
                        let width = ui.available_width() / profile.levels.len() as f32;
                        ui.spacing_mut().item_spacing.x = 0.;
                        for level in &profile.levels {
                            ui.add_sized(
                                [width, 14.],
                                egui::Label::new(
                                    egui::RichText::new(profile.display_label(*level, settings))
                                        .monospace()
                                        .size(10.)
                                        .color(if *level == effort {
                                            ui.visuals().text_color()
                                        } else {
                                            ui.visuals().weak_text_color()
                                        }),
                                ),
                            );
                        }
                    });
                    ui.add_space(3.);
                }
            },
        );
    Action {
        selected: action.selected.map(|index| models[index].to_owned()),
        opened: action.opened,
        reasoning,
    }
}

#[cfg(test)]
mod tests;
