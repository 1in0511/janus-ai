use crate::ui::{
    atoms::{self, Icon},
    theme,
};
use eframe::egui::{self, Frame};

pub(crate) enum Action {
    ToggleSidebar,
    NewChat,
}

pub(crate) fn show(
    context: &egui::Context,
    sidebar_openness: f32,
    sidebar_open: bool,
) -> Option<Action> {
    let mut action = None;

    egui::TopBottomPanel::top("titlebar")
        .exact_height(52.)
        .show_separator_line(false)
        .frame(Frame::NONE.fill(theme::palette(context).main))
        .show(context, |ui| {
            if sidebar_openness > 0. {
                let mut sidebar_rect = ui.max_rect();
                sidebar_rect.set_width(theme::SIDEBAR_WIDTH * sidebar_openness);
                ui.painter()
                    .rect_filled(sidebar_rect, 0., theme::palette(context).sidebar);
            }
            let drag = ui.interact(
                ui.max_rect(),
                ui.id().with("window-drag"),
                egui::Sense::click_and_drag(),
            );
            if drag.drag_started() {
                context.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            if drag.double_clicked() {
                context.send_viewport_cmd(egui::ViewportCommand::Maximized(
                    !context.input(|i| i.viewport().maximized.unwrap_or(false)),
                ));
            }
            ui.horizontal_centered(|ui| {
                ui.add_space(if cfg!(target_os = "macos") {
                    84. + 58. * sidebar_openness
                } else {
                    12.
                });
                let label = if cfg!(target_os = "macos") {
                    t!("显示或隐藏侧栏 ⌘\\", "Show or hide sidebar ⌘\\")
                } else {
                    t!("显示或隐藏侧栏 Ctrl+\\", "Show or hide sidebar Ctrl+\\")
                };
                if atoms::icon_button(ui, Icon::Sidebar, label, 34., false).clicked() {
                    action = Some(Action::ToggleSidebar);
                    context.request_repaint();
                }
                if sidebar_openness < 1. {
                    ui.scope(|ui| {
                        ui.multiply_opacity(1. - sidebar_openness);
                        ui.add_enabled_ui(!sidebar_open, |ui| {
                            let label = if cfg!(target_os = "macos") {
                                t!("新建对话 ⌘N", "New chat ⌘N")
                            } else {
                                t!("新建对话 Ctrl+N", "New chat Ctrl+N")
                            };
                            if atoms::icon_button(ui, Icon::New, label, 34., false).clicked() {
                                action = Some(Action::NewChat);
                            }
                        });
                    });
                }
            });
        });

    action
}
