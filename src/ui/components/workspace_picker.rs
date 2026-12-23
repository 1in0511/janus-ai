use crate::ui::atoms::{self, Icon, MenuItem, TooltipExt};
use eframe::egui;
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub(crate) enum Action {
    Choose,
    Clear,
    /// One of the folders other chats worked in.
    Open(PathBuf),
    /// Show the chat's folder in the system's file manager.
    Reveal,
    /// Open the chat's folder in the editor found at this place in
    /// `editors::installed`.
    Edit(usize),
}

/// A menu item's label for each editor installed, in `editors::installed` order.
pub(crate) fn editor_labels() -> Vec<String> {
    crate::platform::editors::installed()
        .iter()
        .map(|editor| tf!("在 {} 中打开", "Open in {}", editor.name))
        .collect()
}

/// What showing a folder in the file manager is called here.
pub(crate) fn reveal_label() -> &'static str {
    if cfg!(target_os = "macos") {
        t!("在访达中显示", "Show in Finder")
    } else if cfg!(windows) {
        t!("在文件资源管理器中显示", "Show in File Explorer")
    } else {
        t!("在文件管理器中打开", "Open in file manager")
    }
}

/// The chat's folder, with a click offering the `recent` folders other chats used,
/// newest first, or the folder dialog straight away when there are none.
pub(crate) fn show(
    ui: &mut egui::Ui,
    workspace: Option<&Path>,
    recent: &[PathBuf],
) -> Option<Action> {
    let mut action = None;
    let editors = editor_labels();
    ui.spacing_mut().item_spacing.x = 2.;
    let label = workspace
        .and_then(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| {
            workspace
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| t!("选择工作区", "Choose workspace").into())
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
    // With two points to spare: cut to the very width, a name can lose its end.
    let width = (18. + ui.spacing().icon_spacing + label_width + 2.).clamp(32., 180.);
    let response = ui.add_sized(
        [width, 32.],
        egui::Button::image_and_text(image, label)
            .frame(false)
            .truncate(),
    );
    if recent.is_empty() {
        if response.clicked() {
            action = Some(Action::Choose);
        }
    } else {
        let names: Vec<String> = recent.iter().map(|path| folder_name(path)).collect();
        let paths: Vec<String> = recent
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        let items: Vec<MenuItem<'_>> = names
            .iter()
            .zip(&paths)
            .map(|(name, path)| MenuItem::new(name, Icon::Folder).hint(path))
            .chain(std::iter::once(MenuItem::new(
                t!("选择其他文件夹…", "Choose another folder…"),
                Icon::New,
            )))
            .chain(workspace.map(|_| MenuItem::new(reveal_label(), Icon::Folder)))
            .chain(
                editors
                    .iter()
                    .filter(|_| workspace.is_some())
                    .map(|label| MenuItem::new(label, Icon::CodeFile)),
            )
            .collect();
        match atoms::menu_below(ui, &response, &items, 240.) {
            Some(index) if index < recent.len() => {
                action = Some(Action::Open(recent[index].clone()))
            }
            Some(index) if index == recent.len() => action = Some(Action::Choose),
            Some(index) if index == recent.len() + 1 => action = Some(Action::Reveal),
            Some(index) => action = Some(Action::Edit(index - recent.len() - 2)),
            None => {}
        }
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
    let items: Vec<MenuItem<'_>> = [
        MenuItem::new(t!("更换工作区…", "Change workspace…"), Icon::Folder),
        MenuItem::new(t!("移除工作区", "Remove workspace"), Icon::Close)
            .enabled(workspace.is_some()),
        MenuItem::new(reveal_label(), Icon::Folder).enabled(workspace.is_some()),
    ]
    .into_iter()
    .chain(
        editors
            .iter()
            .filter(|_| workspace.is_some())
            .map(|label| MenuItem::new(label, Icon::CodeFile)),
    )
    .collect();
    match atoms::context_menu(ui, &response, &items) {
        Some(0) => action = Some(Action::Choose),
        Some(1) => action = Some(Action::Clear),
        Some(2) => action = Some(Action::Reveal),
        Some(index) => action = Some(Action::Edit(index - 3)),
        None => {}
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

fn folder_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}
