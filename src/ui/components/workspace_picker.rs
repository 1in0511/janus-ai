use crate::ui::atoms::{self, Icon, MenuItem, TooltipExt};
use eframe::egui;
use std::path::Path;

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Choose,
    Clear,
}

pub(crate) fn show(ui: &mut egui::Ui, workspace: Option<&Path>) -> Option<Action> {
    let mut action = None;
    ui.spacing_mut().item_spacing.x = 2.;
    let label = workspace
        .and_then(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| {
            workspace
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| t!("选择工作区", "Select workspace").into())
        });
    let (uri, svg) = Icon::Folder.svg();
    let image = egui::Image::from_bytes(uri, svg)
        .tint(ui.visuals().weak_text_color())
        .fit_to_exact_size(egui::vec2(18., 18.));
    let label_width = ui
        .painter()
        .layout_no_wrap(
            label.clone(),
            egui::TextStyle::Button.resolve(ui.style()),
            ui.visuals().text_color(),
        )
        .size()
        .x;
    let width = (18. + ui.spacing().icon_spacing + label_width).clamp(32., 160.);
    let response = ui.add_sized(
        [width, 32.],
        egui::Button::image_and_text(image, label)
            .frame(false)
            .truncate(),
    );
    if response.clicked() {
        action = Some(Action::Choose);
    }
    let tooltip = workspace
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| {
            t!(
                "选择文件夹以启用 Agent",
                "Choose a folder to enable the agent"
            )
            .into()
        });
    match atoms::context_menu(
        ui,
        &response,
        &[
            MenuItem::new(t!("更换工作区…", "Change workspace…"), Icon::Folder),
            MenuItem::new(t!("移除工作区", "Remove workspace"), Icon::Close)
                .enabled(workspace.is_some()),
        ],
    ) {
        Some(0) => action = Some(Action::Choose),
        Some(1) => action = Some(Action::Clear),
        _ => {}
    }
    response.tooltip(tooltip);
    if workspace.is_some()
        && atoms::icon_button(
            ui,
            Icon::Close,
            t!("移除工作区", "Remove workspace"),
            24.,
            false,
        )
        .clicked()
    {
        action = Some(Action::Clear);
    }
    action
}
