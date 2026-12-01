use super::controls;
use crate::domain::{Settings, settings::SendShortcut};
use crate::ui::atoms;
use eframe::egui;

pub(super) fn show(ui: &mut egui::Ui, settings: &mut Settings) -> bool {
    let mut changed = false;
    let p = &mut settings.preferences;
    controls::section(ui, "阅读", "使用系统字体，调整后即时预览。");
    changed |= atoms::slider(ui, "全局字号", &mut p.font_size, 12. ..=22., 1.).changed();
    changed |= atoms::slider(ui, "代码字号", &mut p.code_font_size, 10. ..=22., 1.).changed();
    changed |= atoms::slider(ui, "正文行间距", &mut p.line_spacing, 1.2..=2., 0.05).changed();
    ui.add_space(24.);
    controls::section(ui, "输入", "保留 Shift + Enter 换行。");
    changed |= controls::choice(
        ui,
        "发送快捷键",
        &mut p.send_shortcut,
        &[
            (SendShortcut::Enter, "Enter"),
            (
                SendShortcut::CommandEnter,
                if cfg!(target_os = "macos") {
                    "⌘ Enter"
                } else {
                    "Ctrl + Enter"
                },
            ),
        ],
    );
    changed |= atoms::slider(
        ui,
        "输入框最大高度",
        &mut p.input_max_height,
        80. ..=360.,
        10.,
    )
    .changed();
    changed
}
