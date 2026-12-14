use super::controls;
use crate::ui::{identity, layout::control_row, theme};
use eframe::egui::{self, RichText};

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
const NOTICE: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/NOTICE"));

/// A new bug report with this version and system filled in, and nothing else about the
/// user's setup.
pub(crate) fn bug_report_url() -> String {
    let system = if cfg!(target_os = "macos") {
        "macOS"
    } else if cfg!(windows) {
        "Windows"
    } else {
        "Linux"
    };
    format!(
        "{REPOSITORY}/issues/new?template=bug_report.yml&version={}&os={system}",
        env!("CARGO_PKG_VERSION")
    )
}

#[derive(Debug, Default, PartialEq)]
pub(crate) enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available {
        version: String,
        /// What the release says is new, in Markdown; empty when it says nothing.
        notes: String,
        /// The address of its installer for this computer, when it has one.
        download: Option<String>,
    },
    Unpublished,
    Failed(String),
}

pub(super) fn show(
    ui: &mut egui::Ui,
    status: &UpdateStatus,
    draft: &mut crate::domain::Settings,
    action: &mut super::Action,
) {
    ui.horizontal(|ui| {
        ui.add(
            egui::Image::from_bytes("bytes://janus/app.svg", identity::icon_svg().as_bytes())
                .fit_to_exact_size(egui::vec2(72., 72.))
                .alt_text(identity::NAME),
        );
        ui.vertical(|ui| {
            ui.label(
                RichText::new(identity::NAME)
                    .strong()
                    .size(theme::font_size(ui.ctx()) + 6.),
            );
            ui.label(RichText::new(tf!("版本 {}", "Version {}", env!("CARGO_PKG_VERSION"))).weak());
        });
    });
    ui.add_space(8.);
    ui.label(t!(
        "面向工作区的桌面 Agent。",
        "A desktop agent for your workspace."
    ));
    ui.add_space(12.);
    action.check_updates = ui
        .horizontal(|ui| {
            let checking = matches!(status, UpdateStatus::Checking);
            let clicked = ui
                .add_enabled(
                    !checking,
                    egui::Button::new(t!("检查更新", "Check for updates")),
                )
                .clicked();
            if checking {
                ui.add(egui::Spinner::new().size(16.));
                ui.weak(t!("正在检查…", "Checking…"));
            } else if let UpdateStatus::Available { download, .. } = status {
                ui.hyperlink_to(
                    t!("下载新版本", "Download the new version"),
                    download
                        .clone()
                        .unwrap_or_else(|| format!("{REPOSITORY}/releases/latest")),
                );
            }
            clicked
        })
        .inner;
    match status {
        UpdateStatus::UpToDate => {
            ui.weak(t!("当前已是最新版本", "You are on the latest version"));
        }
        UpdateStatus::Available { version, notes, .. } => {
            ui.weak(tf!(
                "发现新版本 {version}",
                "New version available: {version}"
            ));
            if !notes.is_empty() {
                egui::CollapsingHeader::new(t!("更新内容", "What's new"))
                    .id_salt("release-notes")
                    .default_open(true)
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("release-notes-scroll")
                            .max_height(320.)
                            .show(ui, |ui| {
                                crate::ui::content::message(ui, notes, &mut None);
                            });
                    });
            }
        }
        UpdateStatus::Unpublished => {
            ui.weak(t!("尚未发布正式版本", "No stable release yet"));
        }
        UpdateStatus::Failed(error) => {
            ui.colored_label(theme::palette(ui.ctx()).error_text(), error);
        }
        UpdateStatus::Idle | UpdateStatus::Checking => {}
    }
    ui.add_space(4.);
    action.edited |= ui
        .checkbox(
            &mut draft.preferences.check_updates,
            t!("启动时检查更新", "Check for updates when Janus starts"),
        )
        .on_hover_text(t!(
            "启动时向 GitHub 查询一次最新发行版，有新版本时在窗口底部提示；不发送任何对话内容或个人数据",
            "Asks GitHub for the latest release once at startup and points out a newer one at the bottom of the window. No chats or personal data are sent."
        ))
        .changed();
    ui.add_space(24.);

    shortcuts(ui);
    ui.add_space(24.);

    controls::section(ui, t!("项目", "Project"), "");
    for (label, title, url) in [
        (
            t!("源代码", "Source code"),
            t!("GitHub 仓库", "GitHub repository"),
            REPOSITORY.to_owned(),
        ),
        (
            t!("问题反馈", "Feedback"),
            t!("提交 Issue", "Open an issue"),
            bug_report_url(),
        ),
    ] {
        control_row(ui, |ui, _| {
            ui.label(label);
            ui.hyperlink_to(title, url);
        });
    }
    ui.add_space(24.);

    controls::section(ui, t!("开源与致谢", "Open source and credits"), "");
    control_row(ui, |ui, _| {
        ui.label(t!("开源许可", "License"));
        ui.hyperlink_to(
            env!("CARGO_PKG_LICENSE"),
            format!("{REPOSITORY}/blob/main/LICENSE"),
        );
    });
    control_row(ui, |ui, _| {
        ui.label(t!("第三方组件", "Third-party components"));
        ui.hyperlink_to(
            t!("版权与许可声明", "Copyright and license notices"),
            format!("{REPOSITORY}/blob/main/NOTICE"),
        );
    });
    ui.add_space(12.);
    if let Some(copyright) = NOTICE.lines().find(|line| line.starts_with("Copyright ")) {
        ui.label(RichText::new(copyright).weak());
    }
}

fn shortcuts(ui: &mut egui::Ui) {
    use egui::{Key, KeyboardShortcut, Modifiers};
    let format = |modifiers, key| {
        ui.ctx()
            .format_shortcut(&KeyboardShortcut::new(modifiers, key))
    };
    let send = match theme::preferences(ui.ctx()).send_shortcut {
        crate::domain::settings::SendShortcut::Enter => format(Modifiers::NONE, Key::Enter),
        crate::domain::settings::SendShortcut::CommandEnter => {
            format(Modifiers::COMMAND, Key::Enter)
        }
    };
    let rows = [
        (t!("发送消息", "Send a message"), send),
        (
            t!(
                "编辑上一条消息（输入框为空时）",
                "Edit your last message (when the message box is empty)"
            ),
            format(Modifiers::NONE, Key::ArrowUp),
        ),
        (
            t!(
                "回复结束后再发送（回复进行中）",
                "Send after the reply finishes (while replying)"
            ),
            format(Modifiers::NONE, Key::Tab),
        ),
        (
            t!("新建对话", "New chat"),
            format(Modifiers::COMMAND, Key::N),
        ),
        (
            t!(
                "在当前对话的文件夹新建对话",
                "New chat in this chat's folder"
            ),
            format(Modifiers::COMMAND | Modifiers::SHIFT, Key::N),
        ),
        (
            t!("搜索对话", "Search chats"),
            format(Modifiers::COMMAND, Key::K),
        ),
        (
            t!("显示或隐藏侧栏", "Show or hide the sidebar"),
            format(Modifiers::COMMAND, Key::Backslash),
        ),
        (
            t!("打开侧栏中的第 1–9 个对话", "Open chats 1–9 in the sidebar"),
            format!(
                "{} … {}",
                format(Modifiers::COMMAND, Key::Num1),
                format(Modifiers::COMMAND, Key::Num9)
            ),
        ),
        (
            t!("下一个 / 上一个对话", "Next / previous chat"),
            format!(
                "{} / {}",
                format(Modifiers::CTRL, Key::Tab),
                format(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab)
            ),
        ),
        (
            t!(
                "在侧栏中选中多个对话，一起删除",
                "Pick several chats in the sidebar to delete together"
            ),
            {
                // A modifier as shortcuts show it, before a click instead of a key.
                let held = |modifiers| {
                    let shown = format(modifiers, Key::A);
                    let shown = shown.trim_end_matches('A');
                    if shown.ends_with('+') {
                        shown.to_owned()
                    } else {
                        format!("{shown} ")
                    }
                };
                let click = t!("点击", "click");
                format!(
                    "{}{click} / {}{click}",
                    held(Modifiers::COMMAND),
                    held(Modifiers::SHIFT)
                )
            },
        ),
        (
            t!("在对话中查找", "Find in chat"),
            format(Modifiers::COMMAND, Key::F),
        ),
        (
            t!("下一个 / 上一个结果", "Next / previous result"),
            format!(
                "{} / {}",
                format(Modifiers::COMMAND, Key::G),
                format(Modifiers::COMMAND | Modifiers::SHIFT, Key::G)
            ),
        ),
        (
            t!("打开设置", "Open settings"),
            format(Modifiers::COMMAND, Key::Comma),
        ),
        (
            t!(
                "放大 / 缩小 / 恢复界面大小",
                "Zoom in / zoom out / reset zoom"
            ),
            format!(
                "{} / {} / {}",
                format(Modifiers::COMMAND, Key::Plus),
                format(Modifiers::COMMAND, Key::Minus),
                format(Modifiers::COMMAND, Key::Num0)
            ),
        ),
        (
            t!(
                "关闭弹出内容，或停止回复",
                "Close the open panel, or stop the reply"
            ),
            format(Modifiers::NONE, Key::Escape),
        ),
    ];
    controls::section(ui, t!("快捷键", "Keyboard shortcuts"), "");
    for (label, keys) in rows {
        control_row(ui, |ui, _| {
            ui.label(label);
            ui.label(RichText::new(keys).weak());
        });
    }
}
