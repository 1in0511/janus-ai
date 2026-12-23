mod about;
pub(crate) use about::{UpdateStatus, bug_report_url};
mod workspace;
use crate::ui::components::preference_fields as controls;
mod data;
mod general;
mod prompts;
mod services;
pub(crate) use services::focus_service_key;

use crate::{
    domain::Settings,
    ui::{
        layout::{centered, scroll},
        theme,
    },
    workspace::knowledge::Knowledge,
};
use eframe::egui::{self, Frame, Margin, RichText, ScrollArea};
use std::{path::PathBuf, time::Duration};

#[derive(Debug, Default, PartialEq)]
pub(crate) enum ConnectionStatus {
    #[default]
    Idle,
    Testing,
    Connected(Duration),
    Failed(String),
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Tab {
    #[default]
    Services,
    General,
    Workspace,
    Data,
    About,
}

#[derive(Default)]
pub(crate) struct Action {
    pub edited: bool,
    pub test_connection: bool,
    pub check_updates: bool,
    pub data: Option<DataAction>,
}

#[derive(Clone, Copy)]
pub(crate) enum DataAction {
    OpenDirectory,
    Export,
    Import,
    ExportSettings,
    ImportSettings,
    ClearImages,
    OpenKept,
}

pub(crate) struct DataInfo {
    pub path: Option<PathBuf>,
    pub database_bytes: u64,
    /// Copies of the data file in `backups/` and their size; counted only while the
    /// Data tab is open.
    pub backups: usize,
    pub backup_bytes: u64,
    pub image_bytes: usize,
    pub conversations: usize,
    pub busy: bool,
    /// Whether copies of files the tools deleted or wrote over are kept; looked at only
    /// while the Data tab is open.
    pub kept_files: bool,
    /// What model calls used, month by month; filled in only while the Data tab is open.
    pub usage: Vec<crate::domain::execution::MonthSpend>,
}

#[cfg(test)]
pub(crate) fn show_data_tab(context: &egui::Context) {
    context.data_mut(|data| data.insert_temp(egui::Id::new("settings-tab"), Tab::Data));
}

/// Shows Model services when the page is next drawn.
pub(crate) fn show_services_tab(context: &egui::Context) {
    context.data_mut(|data| data.insert_temp(egui::Id::new("settings-tab"), Tab::Services));
}

#[cfg(test)]
pub(crate) fn show_general_tab(context: &egui::Context) {
    context.data_mut(|data| data.insert_temp(egui::Id::new("settings-tab"), Tab::General));
}

/// Whether the settings page shows the Data tab, the only one that needs `DataInfo::usage`.
pub(crate) fn showing_data(context: &egui::Context) -> bool {
    context.data(|data| data.get_temp::<Tab>(egui::Id::new("settings-tab"))) == Some(Tab::Data)
}

/// Whether it shows the Workspace tab, the only one that lists the skills.
pub(crate) fn showing_workspace(context: &egui::Context) -> bool {
    context.data(|data| data.get_temp::<Tab>(egui::Id::new("settings-tab"))) == Some(Tab::Workspace)
}

#[cfg(test)]
pub(crate) fn show_workspace_tab(context: &egui::Context) {
    context.data_mut(|data| data.insert_temp(egui::Id::new("settings-tab"), Tab::Workspace));
}

pub(crate) struct WorkspaceInstructions {
    pub workspace: crate::workspace::Workspace,
    pub text: String,
    pub saved: String,
    pub error: Option<String>,
}

pub(crate) fn show(
    context: &egui::Context,
    draft: &mut Settings,
    status: &ConnectionStatus,
    workspace: Option<&mut WorkspaceInstructions>,
    knowledge: Option<&Knowledge>,
    info: &DataInfo,
    update_status: &UpdateStatus,
) -> Action {
    let mut action = Action::default();
    let id = egui::Id::new("settings-tab");
    let mut tab = context
        .data(|data| data.get_temp::<Tab>(id))
        .unwrap_or_default();
    egui::TopBottomPanel::top("settings-heading")
        .show_separator_line(false)
        .frame(
            Frame::NONE
                .fill(theme::palette(context).main)
                .inner_margin(Margin::symmetric(24, 10)),
        )
        .show(context, |ui| {
            centered(ui, theme::SETTINGS_WIDTH, |ui| {
                ui.label(RichText::new(t!("设置", "Settings")).strong());
                ui.add_space(8.);
                ui.horizontal(|ui| {
                    theme::quiet_selection(ui);
                    for (value, label) in [
                        (Tab::Services, t!("模型服务", "Model services")),
                        (Tab::General, t!("通用", "General")),
                        (Tab::Workspace, t!("工作区与工具", "Workspace and tools")),
                        (Tab::Data, t!("数据", "Data")),
                        (Tab::About, t!("关于", "About")),
                    ] {
                        ui.selectable_value(&mut tab, value, label);
                    }
                });
            });
        });
    context.data_mut(|data| data.insert_temp(id, tab));
    egui::CentralPanel::default()
        .frame(Frame::NONE.fill(theme::palette(context).main))
        .show(context, |ui| {
            scroll::show(
                ui,
                ("settings-form", tab as u8),
                ScrollArea::vertical().auto_shrink([false, false]),
                |ui| {
                    Frame::NONE
                        .inner_margin(Margin::symmetric(24, 0))
                        .show(ui, |ui| {
                            centered(ui, theme::SETTINGS_WIDTH, |ui| {
                                ui.add_space(16.);
                                match tab {
                                    Tab::Services => services::show(ui, draft, status, &mut action),
                                    Tab::General => action.edited = general::show(ui, draft),
                                    Tab::Workspace => {
                                        action.edited =
                                            workspace::show(ui, draft, workspace, knowledge)
                                    }
                                    Tab::Data => action.data = data::show(ui, info),
                                    Tab::About => {
                                        about::show(ui, update_status, draft, &mut action)
                                    }
                                }
                                ui.add_space(24.);
                            });
                        });
                },
            );
        });
    action
}

#[cfg(test)]
mod tests;
