use super::{model_picker, workspace_picker};
use crate::ui::{
    atoms::{self, Icon},
    layout::centered,
    theme,
};
use eframe::egui::{self, Align, Frame, Key, Layout, Margin, Modifiers, TextEdit};
use std::path::Path;

pub(crate) struct Composer<'a> {
    pub chat: u64,
    pub text: &'a mut String,
    pub attachments: &'a [crate::domain::attachment::Attachment],
    pub attaching: bool,
    pub workspace: Option<&'a Path>,
    pub busy: bool,
    pub focus: &'a mut bool,
    pub can_focus: bool,
    pub models: model_picker::ModelList<'a>,
    pub force_model_menu: bool,
    pub settings: &'a crate::domain::Settings,
}

#[derive(Default)]
pub(crate) struct Action {
    pub send: bool,
    pub attach: bool,
    pub paste_image: bool,
    pub remove_attachment: Option<usize>,
    pub stop: bool,
    pub draft_changed: bool,
    pub workspace: Option<workspace_picker::Action>,
    pub model: model_picker::Action,
}

pub(crate) fn show(ui: &mut egui::Ui, props: Composer<'_>) -> Action {
    let mut action = Action::default();
    let fill = theme::palette(ui.ctx()).input;
    centered(ui, theme::CONTENT_WIDTH, |ui| {
        let edit_id = ui.make_persistent_id(("composer", props.chat));
        Frame::NONE
            .fill(fill)
            .corner_radius(24)
            .inner_margin(Margin {
                left: 20,
                right: 12,
                top: 16,
                bottom: 10,
            })
            .show(ui, |ui| {
                let preferences = props.settings.preferences;
                let command_send = preferences.send_shortcut
                    == crate::domain::settings::SendShortcut::CommandEnter;
                if ui.memory(|m| m.has_focus(edit_id)) {
                    action.paste_image = ui.input(|input| input.events.iter().any(|event| matches!(event, egui::Event::Key { key: Key::V, pressed: false, modifiers, .. } if modifiers.command)));
                    action.send = ui.input_mut(|input| {
                        let mut send=false;
                        input.events.retain(|event| {
                            let matches=matches!(event,egui::Event::Key { key:Key::Enter,pressed:true,modifiers,.. }
                                if modifiers.matches_exact(if command_send { Modifiers::COMMAND } else { Modifiers::NONE }));
                            send |= matches;
                            !matches
                        });
                        send
                    });
                }
                action.remove_attachment = ui.push_id(("draft-attachments", props.chat), |ui| {
                    super::attachments::show(ui, props.attachments, true)
                }).inner;
                if props.attaching { ui.horizontal(|ui| { ui.spinner(); ui.weak("正在添加附件…"); }); }
                let edit = crate::ui::layout::scroll::show(
                    ui,
                    ("composer-text", props.chat),
                    egui::ScrollArea::vertical()
                        .max_height(preferences.input_max_height)
                        .auto_shrink([false, true]),
                    |ui| {
                        ui.add(
                            TextEdit::multiline(props.text)
                                .id(edit_id)
                                .hint_text("发送消息")
                                .frame(false)
                                .desired_width(f32::INFINITY)
                                .desired_rows(2)
                                .return_key(egui::KeyboardShortcut::new(
                                    if command_send {
                                        Modifiers::NONE
                                    } else {
                                        Modifiers::SHIFT
                                    },
                                    Key::Enter,
                                )),
                        )
                    },
                )
                .inner;
                if *props.focus && props.can_focus {
                    edit.request_focus();
                    *props.focus = false;
                }
                if edit.changed() {
                    action.draft_changed = true;
                }
                ui.add_space(4.);
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 36.), Layout::left_to_right(Align::Center), |ui| {
                    ui.add_enabled_ui(!props.attaching, |ui| {
                        action.attach = atoms::circle_button(ui, Icon::Attach, "添加图片或文件", 32.).clicked();
                    });
                    ui.add_enabled_ui(!props.busy, |ui| {
                        action.workspace = workspace_picker::show(ui, props.workspace);
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if props.busy && props.text.trim().is_empty() && props.attachments.is_empty() {
                            action.stop =
                                atoms::icon_button(ui, Icon::Stop, "停止生成", 36., true).clicked();
                        } else {
                            ui.add_enabled_ui(!props.attaching && (!props.text.trim().is_empty() || !props.attachments.is_empty()), |ui| {
                                action.send |=
                                    atoms::icon_button(ui, Icon::Send, if props.busy { "打断并发送" } else { "发送消息" }, 36., true)
                                        .clicked();
                            });
                        }

                        action.model = model_picker::show(ui, props.models, props.force_model_menu, props.settings);
                    });
                });
            });
    });

    action.send &= !props.attaching;
    action
}

#[cfg(test)]
mod tests;
