use super::diff_preview;
use crate::{
    domain::{changes::FileChange, execution::Step},
    ui::{
        atoms::{self, Icon, MenuItem},
        content,
        theme::trace_body_font_size,
    },
};
use eframe::egui::{self, RichText};
use std::collections::HashMap;

pub(super) struct Change<'a> {
    pub path: &'a str,
    pub before: Option<&'a str>,
    pub after: &'a str,
}

/// What a changed file's menu asks of the app, which knows the folder its path is in.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum FileAsk {
    /// Show the file in the system's file manager.
    Reveal(String),
    CopyPath(String),
    /// Open the file in the editor found at this place in `editors::installed`.
    Edit(String, usize),
}

fn asked_id() -> egui::Id {
    egui::Id::new("changed-file-ask")
}

/// What a changed file's menu asked for this frame, once.
pub(crate) fn take_file_ask(context: &egui::Context) -> Option<FileAsk> {
    context.data_mut(|data| {
        let asked = data.get_temp::<FileAsk>(asked_id());
        data.remove::<FileAsk>(asked_id());
        asked
    })
}

pub(super) fn collect(steps: &[Step]) -> Vec<Change<'_>> {
    let mut positions = HashMap::new();
    let mut files: Vec<Change<'_>> = Vec::new();
    for change in steps
        .iter()
        .flat_map(|step| step.change.iter().chain(&step.changes))
    {
        if let Some(&index) = positions.get(change.path.as_str()) {
            let file: &mut Change<'_> = &mut files[index];
            file.after = &change.after;
        } else {
            positions.insert(change.path.as_str(), files.len());
            files.push(Change {
                path: &change.path,
                before: change.before.as_deref(),
                after: &change.after,
            });
        }
    }
    files.retain(|file| file.before != Some(file.after));
    files
}

pub(super) fn show(
    ui: &mut egui::Ui,
    steps: &[Step],
    preview: &mut Option<content::PreviewRequest>,
) {
    let files = collect(steps);
    if files.is_empty() {
        return;
    }
    let id = ui.id().with("changed-files");
    let mut all = ui.data(|data| data.get_temp::<bool>(id.with("all")).unwrap_or(false));
    let mut selected = ui.data(|data| data.get_temp::<String>(id.with("selected")));
    let visible = if all { files.len() } else { files.len().min(3) };
    let mut hovered = None;
    let live = steps
        .iter()
        .any(|step| step.status == crate::domain::execution::StepStatus::Running);
    ui.scope(|ui| {
        ui.set_width(ui.available_width().min(crate::ui::theme::TOOL_CHIPS_WIDTH));
        ui.add_space(7.);
        ui.separator();
        ui.add_space(6.);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6., 6.);
            for (index, file) in files.iter().enumerate().take(visible) {
                let chip_id = id.with(file.path);
                let opacity =
                    atoms::appearance(ui, chip_id, live, 0.25, index.min(3) as f64 * 0.08);
                let diff = content::text_diff(ui, file.before.unwrap_or(""), file.after);
                let filename = std::path::Path::new(file.path)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or(file.path);
                let previous_opacity = ui.opacity();
                ui.multiply_opacity(opacity);
                // Allocate directly in the wrapping row so each chip can use the full row width.
                let response = atoms::file_chip(
                    ui,
                    chip_id,
                    filename,
                    diff.added,
                    diff.removed,
                    selected.as_deref() == Some(file.path),
                );
                ui.set_opacity(previous_opacity);
                let editors = super::super::workspace_picker::editor_labels();
                let items: Vec<_> = [
                    MenuItem::new(super::super::workspace_picker::reveal_label(), Icon::Folder),
                    MenuItem::new(t!("复制路径", "Copy path"), Icon::Copy),
                ]
                .into_iter()
                .chain(
                    editors
                        .iter()
                        .map(|label| MenuItem::new(label, Icon::CodeFile)),
                )
                .collect();
                let asked = match atoms::context_menu(ui, &response, &items) {
                    Some(0) => Some(FileAsk::Reveal(file.path.to_owned())),
                    Some(1) => Some(FileAsk::CopyPath(file.path.to_owned())),
                    Some(index) => Some(FileAsk::Edit(file.path.to_owned(), index - 2)),
                    None => None,
                };
                if let Some(asked) = asked {
                    ui.data_mut(|data| data.insert_temp(asked_id(), asked));
                }
                if response.clicked() {
                    selected = if selected.as_deref() == Some(file.path) {
                        None
                    } else {
                        Some(file.path.into())
                    };
                }
                // Not under the chip's menu, which it would cover.
                if ui.is_enabled()
                    && (response.hovered() || response.has_focus())
                    && response.rect.intersects(ui.clip_rect())
                    && !ui.memory(|memory| memory.any_popup_open())
                {
                    hovered = Some((index, response.rect, diff));
                }
            }
            if files.len() > 3 {
                let label = if all {
                    t!("收起", "Show less").into()
                } else {
                    tf!("还有 {} 个", "+{} more", files.len() - 3)
                };
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(label)
                                .monospace()
                                .size(trace_body_font_size(ui.ctx()) - 1.)
                                .weak(),
                        )
                        .frame(false)
                        .min_size(egui::vec2(0., 28.)),
                    )
                    .clicked()
                {
                    all = !all;
                    if !all
                        && selected
                            .as_deref()
                            .is_some_and(|path| files.iter().skip(3).any(|file| file.path == path))
                    {
                        selected = None;
                    }
                }
            }
        });
    });
    if let Some(file) = selected
        .as_deref()
        .and_then(|path| files.iter().find(|file| file.path == path))
    {
        ui.add_space(5.);
        let change = FileChange {
            path: file.path.into(),
            before: file.before.map(str::to_owned),
            after: file.after.into(),
        };
        ui.push_id(("full-file-diff", file.path), |ui| {
            content::file_change(ui, &change, preview)
        });
    }
    if let Some((index, anchor, diff)) = hovered {
        diff_preview::show(ui, id, files[index].path, anchor, &diff);
    }
    ui.data_mut(|data| {
        data.insert_temp(id.with("all"), all);
        if let Some(selected) = selected {
            data.insert_temp(id.with("selected"), selected);
        } else {
            data.remove::<String>(id.with("selected"));
        }
    });
}
