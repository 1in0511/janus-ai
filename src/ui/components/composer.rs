use super::{model_picker, workspace_picker};
use crate::ui::{
    atoms::{self, Icon, TooltipExt},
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
    /// What this chat asks of the model on top of the default instructions.
    pub instructions: &'a str,
    pub busy: bool,
    pub focus: &'a mut bool,
    pub can_focus: bool,
    pub models: model_picker::ModelList<'a>,
    pub force_model_menu: bool,
    pub settings: &'a crate::domain::Settings,
    /// Input tokens of this chat's latest model call, for the model shown.
    pub usage: Option<(u64, crate::domain::context::UsageSource)>,
}

#[derive(Default)]
pub(crate) struct Action {
    pub send: bool,
    pub attach: bool,
    pub paste_image: bool,
    pub remove_attachment: Option<usize>,
    pub stop: bool,
    pub draft_changed: bool,
    /// Up arrow in an empty field: edit the last message sent.
    pub edit_last: bool,
    pub workspace: Option<workspace_picker::Action>,
    /// Open this chat's instructions.
    pub instructions: bool,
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
                    if props.text.is_empty() && props.attachments.is_empty() && !props.busy {
                        action.edit_last = ui.input_mut(|input| {
                            input.consume_key(Modifiers::NONE, Key::ArrowUp)
                        });
                    }
                }
                action.remove_attachment = ui.push_id(("draft-attachments", props.chat), |ui| {
                    super::attachments::show(ui, props.attachments, true)
                }).inner;
                if props.attaching { ui.horizontal(|ui| { ui.spinner(); ui.weak(t!("正在添加附件…", "Adding attachments…")); }); }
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
                                .hint_text(t!("发送消息", "Send message"))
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
                        action.attach = atoms::circle_button(ui, Icon::Attach, t!("添加图片或文件", "Add images or files"), 32.).clicked();
                    });
                    ui.add_enabled_ui(!props.busy, |ui| {
                        action.workspace = workspace_picker::show(ui, props.workspace);
                    });
                    action.instructions = instructions_button(ui, props.instructions).clicked();
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if props.busy && props.text.trim().is_empty() && props.attachments.is_empty() {
                            action.stop =
                                atoms::icon_button(ui, Icon::Stop, t!("停止生成", "Stop generating"), 36., true).clicked();
                        } else {
                            ui.add_enabled_ui(!props.attaching && (!props.text.trim().is_empty() || !props.attachments.is_empty()), |ui| {
                                action.send |=
                                    atoms::icon_button(ui, Icon::Send, if props.busy { t!("打断并发送", "Interrupt and send") } else { t!("发送消息", "Send message") }, 36., true)
                                        .clicked();
                            });
                        }

                        action.model = model_picker::show(ui, props.models, props.force_model_menu, props.settings);
                        if let Some(usage) = props.usage {
                            usage_label(ui, usage, props.settings.context_window());
                        }
                    });
                });
            });
    });

    action.send &= !props.attaching;
    action
}

/// How much of the model's window the latest call used, e.g. `12.3K / 200K`.
fn usage_label(
    ui: &mut egui::Ui,
    (tokens, source): (u64, crate::domain::context::UsageSource),
    window: u32,
) {
    use crate::domain::context::UsageSource;
    let how = match source {
        UsageSource::Reported => t!("模型服务报告", "reported by the model service"),
        UsageSource::Calibrated => t!(
            "按上次报告校准的估算",
            "estimated, calibrated to the last report"
        ),
        UsageSource::Estimated => t!("估算", "estimated"),
    };
    let share = tokens as f64 / f64::from(window.max(1));
    let palette = theme::palette(ui.ctx());
    let text = egui::RichText::new(format!(
        "{} / {}",
        compact_tokens(tokens),
        compact_tokens(u64::from(window))
    ))
    .small();
    let text = if share >= 0.9 {
        text.color(palette.error_text())
    } else {
        text.weak()
    };
    ui.label(text).on_hover_text(tf!(
        "上下文：上次模型调用输入 {tokens} tokens（{how}），占模型上限的 {:.0}%。",
        "Context: the last model call took {tokens} tokens as input ({how}), {:.0}% of the model limit.",
        share * 100.
    ));
}

fn compact_tokens(tokens: u64) -> String {
    match tokens {
        0..1_000 => tokens.to_string(),
        1_000..1_000_000 => trim_zero(format!("{:.1}", tokens as f64 / 1e3)) + "K",
        _ => trim_zero(format!("{:.1}", tokens as f64 / 1e6)) + "M",
    }
}

fn trim_zero(number: String) -> String {
    number
        .strip_suffix(".0")
        .map_or(number.clone(), str::to_owned)
}

#[cfg(test)]
mod tests;

/// Opens this chat's instructions: an icon until there are some, then the icon and a
/// word in the link colour, with the instructions in the tooltip.
fn instructions_button(ui: &mut egui::Ui, instructions: &str) -> egui::Response {
    let instructions = instructions.trim();
    if instructions.is_empty() {
        return atoms::circle_button(
            ui,
            Icon::Sparkle,
            t!(
                "对话指令：为这个对话设定角色或要求",
                "Chat instructions: give this chat a role or standing request"
            ),
            32.,
        );
    }
    let accent = ui.visuals().hyperlink_color;
    let (uri, svg) = Icon::Sparkle.svg();
    let image = egui::Image::from_bytes(uri, svg)
        .tint(accent)
        .fit_to_exact_size(egui::vec2(18., 18.));
    let mut preview: String = instructions.chars().take(300).collect();
    if preview.len() < instructions.len() {
        preview.push('…');
    }
    ui.add(
        egui::Button::image_and_text(
            image,
            egui::RichText::new(t!("指令", "Instructions")).color(accent),
        )
        .frame(false)
        .min_size(egui::vec2(32., 32.)),
    )
    .tooltip(tf!(
        "对话指令（点击编辑）：\n{preview}",
        "Chat instructions (click to edit):\n{preview}"
    ))
}
