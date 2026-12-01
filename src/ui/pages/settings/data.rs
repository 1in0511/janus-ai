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
    controls::section(ui, "本地数据", "对话和设置以 SQLite 结构化存储。");
    if let Some(path) = &info.path {
        ui.add(egui::Label::new(RichText::new(path.display().to_string()).weak()).wrap());
    }
    ui.label(format!(
        "{} 个对话 · 数据文件 {}",
        info.conversations,
        size(info.database_bytes)
    ));
    if ui
        .add_enabled(info.path.is_some(), egui::Button::new("打开数据目录"))
        .clicked()
    {
        action = Some(DataAction::OpenDirectory);
    }
    ui.add_space(24.);
    controls::section(
        ui,
        "对话迁移",
        "导出包含对话、执行记录和计划，不导出模型服务配置。导入会新增会话，不覆盖现有记录。",
    );
    ui.add_enabled_ui(!info.busy, |ui| {
        ui.horizontal(|ui| {
            if ui.button("导出所有对话").clicked() {
                action = Some(DataAction::Export);
            }
            if ui.button("导入对话").clicked() {
                action = Some(DataAction::Import);
            }
        });
    });
    if info.busy {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("正在处理…").weak());
        });
    }
    ui.add_space(24.);
    controls::section(ui, "图片缓存", "缓存在内存中，清理后按需重新加载。");
    ui.label(format!("当前占用 {}", size(info.image_bytes as u64)));
    if ui.button("清理图片缓存").clicked() {
        action = Some(DataAction::ClearImages);
    }
    action
}
