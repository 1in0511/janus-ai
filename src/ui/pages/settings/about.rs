use super::controls;
use crate::ui::{identity, layout::control_row, theme};
use eframe::egui::{self, RichText};

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
const NOTICE: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/NOTICE"));

#[derive(Debug, Default, PartialEq)]
pub(crate) enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(String),
    Unpublished,
    Failed(String),
}

pub(super) fn show(ui: &mut egui::Ui, status: &UpdateStatus) -> bool {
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
        "工作区桌面 Agent。",
        "A desktop agent for your workspace."
    ));
    ui.add_space(12.);
    let check = ui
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
            } else if matches!(status, UpdateStatus::Available(_)) {
                ui.hyperlink_to(
                    t!("下载新版本", "Download the new version"),
                    format!("{REPOSITORY}/releases/latest"),
                );
            }
            clicked
        })
        .inner;
    match status {
        UpdateStatus::UpToDate => {
            ui.weak(t!("当前已是最新版本", "You are on the latest version"));
        }
        UpdateStatus::Available(version) => {
            ui.weak(tf!(
                "发现新版本 {version}",
                "New version available: {version}"
            ));
        }
        UpdateStatus::Unpublished => {
            ui.weak(t!("尚未发布正式版本", "No stable release yet"));
        }
        UpdateStatus::Failed(error) => {
            ui.colored_label(theme::palette(ui.ctx()).error_text(), error);
        }
        UpdateStatus::Idle | UpdateStatus::Checking => {}
    }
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
            format!("{REPOSITORY}/issues"),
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
    check
}
