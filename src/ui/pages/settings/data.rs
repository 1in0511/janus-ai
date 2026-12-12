use super::{DataAction, DataInfo, controls};
use eframe::egui::{self, RichText};

pub(super) fn size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / 1048576.)
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.)
    } else {
        format!("{bytes} B")
    }
}

pub(super) fn show(ui: &mut egui::Ui, info: &DataInfo) -> Option<DataAction> {
    let mut action = None;
    controls::section(
        ui,
        t!("本地数据", "Local data"),
        t!(
            "对话和设置以 SQLite 结构化存储。",
            "Chats and settings are stored in SQLite."
        ),
    );
    if let Some(path) = &info.path {
        ui.add(egui::Label::new(RichText::new(path.display().to_string()).weak()).wrap());
    }
    ui.label(tf!(
        "{} 个对话 · 数据文件 {}",
        "{} chats · data file {}",
        info.conversations,
        size(info.database_bytes)
    ));
    if ui
        .add_enabled(
            info.path.is_some(),
            egui::Button::new(t!("打开数据目录", "Open data folder")),
        )
        .clicked()
    {
        action = Some(DataAction::OpenDirectory);
    }
    ui.add_space(24.);
    controls::section(
        ui,
        t!("对话迁移", "Chat transfer"),
        t!(
            "导出包含对话、执行记录和计划，不导出模型服务配置。导入会新增会话，不覆盖现有记录；也可以导入 ChatGPT 或 Claude 导出的数据（.zip 文件或其中的 conversations.json）。",
            "Export includes chats, execution records and plans, but not model service settings. Import adds chats and does not overwrite existing ones; it also takes a ChatGPT or Claude data export (the .zip file or its conversations.json)."
        ),
    );
    ui.add_enabled_ui(!info.busy, |ui| {
        ui.horizontal(|ui| {
            if ui.button(t!("导出所有对话", "Export all chats")).clicked() {
                action = Some(DataAction::Export);
            }
            if ui.button(t!("导入对话", "Import chats")).clicked() {
                action = Some(DataAction::Import);
            }
        });
    });
    if info.busy {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new(t!("正在处理…", "Working…")).weak());
        });
    }
    ui.add_space(24.);
    controls::section(
        ui,
        t!("图片缓存", "Image cache"),
        t!(
            "缓存在内存中，清理后按需重新加载。",
            "Cached in memory. Images reload on demand after clearing."
        ),
    );
    ui.label(tf!(
        "当前占用 {}",
        "Using {}",
        size(info.image_bytes as u64)
    ));
    if ui.button(t!("清理图片缓存", "Clear image cache")).clicked() {
        action = Some(DataAction::ClearImages);
    }
    action
}
