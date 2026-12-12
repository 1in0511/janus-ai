use crate::ui::theme;
use eframe::egui::{self, Align, RichText};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    AddService,
    UseLocalServer(crate::domain::settings::LocalServer),
    /// Read settings exported from Janus on another computer.
    ImportSettings,
}

/// The empty chat: a greeting above the composer and, until a model service can be
/// used, a way to add one (or to use the Ollama found on this computer, with this many
/// models); once one can, what choosing a workspace adds.
pub(crate) fn show(
    ui: &mut egui::Ui,
    needs_service: bool,
    local_server: Option<(crate::domain::settings::LocalServer, usize)>,
    has_workspace: bool,
    composer: impl FnOnce(&mut egui::Ui),
) -> Option<Action> {
    let font_size = theme::font_size(ui.ctx()) + 9.;
    let heading_height = font_size * 1.5;
    let gap = 24.;
    let composer_offset = ui.available_height() / 2. + 40.;
    ui.add_space((composer_offset - heading_height - gap - ui.spacing().item_spacing.y).max(20.));
    ui.add_sized(
        [ui.available_width(), heading_height],
        egui::Label::new(
            RichText::new(t!(
                "你好，今天想做些什么？",
                "Hello, what would you like to do today?"
            ))
            .size(font_size)
            .color(theme::palette(ui.ctx()).neutral(45)),
        )
        .wrap()
        .halign(Align::Center),
    );
    ui.add_space(gap);
    composer(ui);
    let mut action = None;
    if needs_service {
        ui.add_space(16.);
        ui.vertical_centered(|ui| {
            if let Some((server, models)) = local_server {
                let name = server.label();
                ui.label(
                    RichText::new(tf!(
                        "这台电脑上的 {name} 正在运行，有 {models} 个模型可用。",
                        "{name} is running on this computer with {models} models."
                    ))
                    .weak(),
                );
                ui.add_space(6.);
                ui.horizontal(|ui| {
                    let local = tf!("使用本机 {name}", "Use local {name}");
                    let other = t!("添加其他服务", "Add another service");
                    // Centre the pair of buttons under the line above them.
                    let font = egui::TextStyle::Button.resolve(ui.style());
                    let width = [local.as_str(), other]
                        .iter()
                        .map(|text| {
                            let galley = ui.fonts(|fonts| {
                                fonts.layout_no_wrap(
                                    text.to_string(),
                                    font.clone(),
                                    egui::Color32::PLACEHOLDER,
                                )
                            });
                            galley.size().x + ui.spacing().button_padding.x * 2.
                        })
                        .sum::<f32>()
                        + ui.spacing().item_spacing.x;
                    ui.add_space(((ui.available_width() - width) / 2.).max(0.));
                    if ui.button(&local).clicked() {
                        action = Some(Action::UseLocalServer(server));
                    }
                    if ui.button(other).clicked() {
                        action = Some(Action::AddService);
                    }
                });
            } else {
                ui.label(
                    RichText::new(t!(
                        "开始前先添加一个模型服务：填写 API 地址和密钥，或连接本机的 Ollama。",
                        "Add a model service to start: enter its API URL and key, or connect a local Ollama."
                    ))
                    .weak(),
                );
                ui.add_space(6.);
                if ui.button(t!("添加模型服务", "Add model service")).clicked() {
                    action = Some(Action::AddService);
                }
            }
            ui.add_space(6.);
            if ui
                .link(t!(
                    "从另一台电脑导入设置…",
                    "Import settings from another computer…"
                ))
                .clicked()
            {
                action = Some(Action::ImportSettings);
            }
        });
    } else if !has_workspace {
        ui.add_space(16.);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new(t!(
                    "选择一个工作区（或把文件夹拖进窗口）后，Janus 可以读写其中的文件、运行命令，并使用 MCP 工具。",
                    "Choose a workspace, or drop a folder on the window, and Janus can read and change its files, run commands and use MCP tools."
                ))
                .weak(),
            );
        });
    }
    action
}
