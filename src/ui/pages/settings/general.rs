use super::controls;
use crate::domain::{
    Settings,
    settings::{Appearance, Language, SendShortcut},
};
use crate::ui::atoms;
use eframe::egui;

pub(super) fn show(ui: &mut egui::Ui, settings: &mut Settings) -> bool {
    let mut changed = false;
    let mut language_changed = false;
    let p = &mut settings.preferences;
    controls::section(
        ui,
        t!("界面语言 · Language", "Language · 界面语言"),
        t!(
            "默认跟随系统语言。",
            "Follows the system language by default."
        ),
    );
    if controls::choice(
        ui,
        t!("语言", "Language"),
        &mut p.language,
        &[
            (Language::System, t!("跟随系统", "System")),
            (Language::Chinese, "简体中文"),
            (Language::English, "English"),
        ],
    ) {
        crate::i18n::apply(p.language);
        language_changed = true;
        changed = true;
    }
    ui.add_space(24.);
    controls::section(
        ui,
        t!("外观", "Appearance"),
        t!(
            "默认跟随系统的浅色或深色模式。",
            "Follows the system's light or dark mode by default."
        ),
    );
    changed |= controls::choice(
        ui,
        t!("配色", "Colors"),
        &mut p.appearance,
        &[
            (Appearance::System, t!("跟随系统", "System")),
            (Appearance::Light, t!("浅色", "Light")),
            (Appearance::Dark, t!("深色", "Dark")),
        ],
    );
    changed |= controls::choice(
        ui,
        t!("侧栏对话", "Sidebar chats"),
        &mut p.chats_by_folder,
        &[
            (false, t!("按时间分组", "By date")),
            (true, t!("按文件夹分组", "By folder")),
        ],
    );
    ui.add_space(24.);
    controls::section(
        ui,
        t!("阅读", "Reading"),
        t!(
            "使用系统字体，调整后即时预览。",
            "Uses system fonts. Changes preview instantly."
        ),
    );
    changed |= atoms::slider(
        ui,
        t!("全局字号", "Font size"),
        &mut p.font_size,
        12. ..=22.,
        1.,
    )
    .changed();
    changed |= atoms::slider(
        ui,
        t!("代码字号", "Code font size"),
        &mut p.code_font_size,
        10. ..=22.,
        1.,
    )
    .changed();
    changed |= atoms::slider(
        ui,
        t!("正文行间距", "Line spacing"),
        &mut p.line_spacing,
        1.2..=2.,
        0.05,
    )
    .changed();
    ui.add_space(24.);
    controls::section(
        ui,
        t!("输入", "Input"),
        t!(
            "保留 Shift + Enter 换行。",
            "Shift + Enter inserts a new line."
        ),
    );
    changed |= controls::choice(
        ui,
        t!("发送快捷键", "Send shortcut"),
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
        t!("输入框最大高度", "Max input height"),
        &mut p.input_max_height,
        80. ..=360.,
        10.,
    )
    .changed();
    ui.add_space(24.);
    changed |= super::prompts::show(ui, &mut settings.prompts);
    if language_changed {
        settings.localize_default_names();
    }
    changed
}
