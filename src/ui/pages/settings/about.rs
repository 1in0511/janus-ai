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
            ui.label(RichText::new(format!("版本 {}", env!("CARGO_PKG_VERSION"))).weak());
        });
    });
    ui.add_space(8.);
    ui.label("工作区桌面 Agent。");
    ui.add_space(12.);
    let check = ui
        .horizontal(|ui| {
            let checking = matches!(status, UpdateStatus::Checking);
            let clicked = ui
                .add_enabled(!checking, egui::Button::new("检查更新"))
                .clicked();
            if checking {
                ui.add(egui::Spinner::new().size(16.));
                ui.weak("正在检查…");
            } else if matches!(status, UpdateStatus::Available(_)) {
                ui.hyperlink_to("下载新版本", format!("{REPOSITORY}/releases/latest"));
            }
            clicked
        })
        .inner;
    match status {
        UpdateStatus::UpToDate => {
            ui.weak("当前已是最新版本");
        }
        UpdateStatus::Available(version) => {
            ui.weak(format!("发现新版本 {version}"));
        }
        UpdateStatus::Unpublished => {
            ui.weak("尚未发布正式版本");
        }
        UpdateStatus::Failed(error) => {
            ui.colored_label(theme::palette(ui.ctx()).error_text(), error);
        }
        UpdateStatus::Idle | UpdateStatus::Checking => {}
    }
    ui.add_space(24.);

    controls::section(ui, "项目", "");
    for (label, title, url) in [
        ("源代码", "GitHub 仓库", REPOSITORY.to_owned()),
        ("问题反馈", "提交 Issue", format!("{REPOSITORY}/issues")),
    ] {
        control_row(ui, |ui, _| {
            ui.label(label);
            ui.hyperlink_to(title, url);
        });
    }
    ui.add_space(24.);

    controls::section(ui, "开源与致谢", "");
    control_row(ui, |ui, _| {
        ui.label("开源许可");
        ui.hyperlink_to(
            env!("CARGO_PKG_LICENSE"),
            format!("{REPOSITORY}/blob/main/LICENSE"),
        );
    });
    control_row(ui, |ui, _| {
        ui.label("第三方组件");
        ui.hyperlink_to("版权与许可声明", format!("{REPOSITORY}/blob/main/NOTICE"));
    });
    ui.add_space(12.);
    if let Some(copyright) = NOTICE.lines().find(|line| line.starts_with("Copyright ")) {
        ui.label(RichText::new(copyright).weak());
    }
    check
}
