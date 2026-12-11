use crate::ui::theme;
use eframe::egui::{self, Align, RichText};

/// The empty chat: a greeting above the composer and, until a model service can be
/// used, a way to add one; once one can, what choosing a workspace adds. Returns
/// whether adding a service was clicked.
pub(crate) fn show(
    ui: &mut egui::Ui,
    needs_service: bool,
    has_workspace: bool,
    composer: impl FnOnce(&mut egui::Ui),
) -> bool {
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
    let mut add_service = false;
    if needs_service {
        ui.add_space(16.);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new(t!(
                    "开始前先添加一个模型服务：填写 API 地址和密钥，或连接本机的 Ollama。",
                    "Add a model service to start: enter its API URL and key, or connect a local Ollama."
                ))
                .weak(),
            );
            ui.add_space(6.);
            add_service = ui.button(t!("添加模型服务", "Add model service")).clicked();
        });
    } else if !has_workspace {
        ui.add_space(16.);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new(t!(
                    "选择一个工作区后，Janus 可以读写其中的文件、运行命令，并使用 MCP 工具。",
                    "Choose a workspace and Janus can read and change its files, run commands and use MCP tools."
                ))
                .weak(),
            );
        });
    }
    add_service
}
