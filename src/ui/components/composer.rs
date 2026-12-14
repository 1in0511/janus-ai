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
    /// What is being added to the message while the message waits for it, and whether
    /// it can be stopped, as reading pages can.
    pub attaching: Option<(&'static str, bool)>,
    /// Whether the web is searched before sending, where it can be (no workspace).
    pub web_search: Option<bool>,
    /// Whether workspace chats only read, in a workspace chat.
    pub read_only: Option<bool>,
    pub workspace: Option<&'a Path>,
    /// The folders other chats worked in, newest first, offered by the workspace button.
    pub recent_workspaces: &'a [std::path::PathBuf],
    /// What this chat asks of the model on top of the default instructions.
    pub instructions: &'a str,
    /// The saved prompts `/` offers, and the name of the one picked for this message.
    pub prompts: &'a [crate::domain::settings::SavedPrompt],
    pub command: Option<&'a str>,
    /// The workspace's files, relative and `/`-separated, that `@` offers.
    pub files: &'a [String],
    pub busy: bool,
    /// Whether the draft goes out by itself when the reply being written finishes.
    pub queued: bool,
    pub focus: &'a mut bool,
    pub can_focus: bool,
    pub models: model_picker::ModelList<'a>,
    pub force_model_menu: bool,
    pub settings: &'a crate::domain::Settings,
    /// Input tokens of this chat's latest model call, for the model shown.
    pub usage: Option<(u64, crate::domain::context::UsageSource)>,
    /// What the whole chat has used so far.
    pub spend: Option<super::message::Spend>,
}

/// A note for a draft with pictures to a model that, by the catalog that lists what
/// models read, does not take them.
fn picture_note(
    settings: &crate::domain::Settings,
    attachments: &[crate::domain::attachment::Attachment],
) -> Option<String> {
    let model = &settings.model;
    (attachments.iter().any(|file| file.is_image())
        && settings.model_images(model) == Some(false))
    .then(|| {
        tf!(
            "{model} 不接受图片输入，这条消息可能会被服务拒绝；可以换一个支持图片的模型",
            "{model} doesn't support image input, so the service may refuse this message; pick a model that does"
        )
    })
}

/// What a workspace chat cannot do with a model its service says calls no tools: it can
/// neither read nor change files, so the service refuses the request.
fn tools_note(settings: &crate::domain::Settings, workspace: Option<&Path>) -> Option<String> {
    let model = &settings.model;
    (workspace.is_some() && settings.model_tools(model) == Some(false)).then(|| {
        tf!(
            "{model} 不能调用工具，而工作区对话要靠工具读写文件、运行命令；请换一个能调用工具的模型，或移除工作区",
            "{model} cannot call tools, which a workspace chat needs to read and change files and run commands; pick a model that can, or remove the workspace"
        )
    })
}

/// Whether the composer shows the prompts or files that match what is typed, with the
/// keyboard in it: Escape then closes the list rather than stopping the reply.
pub(crate) fn suggestions_id() -> egui::Id {
    egui::Id::new("composer-suggestions")
}

/// Set for the composer to close its list.
fn dismiss_id() -> egui::Id {
    egui::Id::new("composer-dismiss-suggestions")
}

/// Closes the list of prompts or files the composer shows.
pub(crate) fn dismiss_suggestions(context: &egui::Context) {
    context.data_mut(|data| {
        data.insert_temp(suggestions_id(), false);
        data.insert_temp(dismiss_id(), true);
    });
}

#[derive(Default)]
pub(crate) struct Action {
    pub send: bool,
    /// Send the draft when the reply being written finishes, or no longer do.
    pub toggle_queue: bool,
    pub attach: bool,
    pub paste_image: bool,
    /// Files copied in a file manager and pasted, to go as attachments.
    pub paste_files: Vec<std::path::PathBuf>,
    /// Text pasted that is too long for the field, to go as a text file instead.
    pub paste_text: Option<String>,
    pub remove_attachment: Option<usize>,
    pub stop: bool,
    /// Stop waiting for the pages the message links to.
    pub stop_reading: bool,
    pub draft_changed: bool,
    /// Up arrow in an empty field: edit the last message sent.
    pub edit_last: bool,
    pub workspace: Option<workspace_picker::Action>,
    /// Open this chat's instructions.
    pub instructions: bool,
    /// Turn searching the web before sending on or off.
    pub toggle_web_search: bool,
    /// Turn read-only workspace chats on or off.
    pub toggle_read_only: bool,
    /// Send this saved prompt with the message, in place of the `/` typed for it.
    pub pick_prompt: Option<usize>,
    /// Send the message without the prompt picked for it.
    pub drop_command: bool,
    /// An `@` is being typed in a workspace chat: the list of its files is wanted.
    pub wants_files: bool,
    /// A file from the `@` list was written into the message.
    pub picked_file: bool,
    pub model: model_picker::Action,
}

/// Pasted text longer than this many characters, or lines, goes as a text file instead
/// of into the field: a long log would slow the field down and could take more of the
/// model's window than it has, where a file is cut to fit.
const LONG_PASTE_CHARS: usize = 20_000;
const LONG_PASTE_LINES: usize = 500;

fn long_paste(text: &str) -> bool {
    text.lines().nth(LONG_PASTE_LINES).is_some() || text.chars().nth(LONG_PASTE_CHARS).is_some()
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
                let focused = ui.memory(|m| m.has_focus(edit_id));
                // Escape closes the list below until the message changes.
                let dismissed_id = edit_id.with("dismissed");
                if ui.data_mut(|data| data.remove_temp::<bool>(dismiss_id()).is_some()) {
                    ui.data_mut(|data| data.insert_temp(dismissed_id, props.text.to_owned()));
                }
                let dismissed = ui
                    .data(|data| data.get_temp::<String>(dismissed_id))
                    .is_some_and(|text| text == *props.text);
                // `/` and part of a name lists the saved prompts that match; the arrows
                // move through them and Enter or Tab takes one instead of sending.
                let matches = props
                    .text
                    .strip_prefix('/')
                    .filter(|_| !dismissed)
                    .filter(|query| !query.contains(char::is_whitespace))
                    .map(|query| prompt_matches(props.prompts, query))
                    .unwrap_or_default();
                // In a workspace chat, `@` and part of a path at the end of the message
                // lists the files that match, picked the same way.
                let at_end = egui::TextEdit::load_state(ui.ctx(), edit_id)
                    .and_then(|state| state.cursor.char_range())
                    .is_none_or(|range| {
                        range.primary.index == range.secondary.index
                            && range.primary.index == props.text.chars().count()
                    });
                // Not only while focused: a click on a row takes the focus first.
                let mention = (props.workspace.is_some()
                    && at_end
                    && matches.is_empty()
                    && !dismissed)
                    .then(|| mention(props.text))
                    .flatten();
                action.wants_files = mention.is_some();
                let files = mention
                    .map(|(_, query)| file_matches(props.files, query))
                    .unwrap_or_default();
                let mention = mention.map(|(at, _)| at);
                let mut pick_file = None;
                let choice_id = edit_id.with("prompt-choice");
                let listed = matches.len().max(files.len());
                ui.data_mut(|data| data.insert_temp(suggestions_id(), focused && listed > 0));
                // The choice starts over at the best match whenever the text changes.
                let typed = {
                    use std::hash::{Hash, Hasher};
                    let mut hasher = std::collections::hash_map::DefaultHasher::new();
                    props.text.hash(&mut hasher);
                    hasher.finish()
                };
                let mut choice = ui
                    .data(|data| data.get_temp::<(u64, usize)>(choice_id))
                    .filter(|(text, _)| *text == typed)
                    .map_or(0, |(_, choice)| choice)
                    .min(listed.saturating_sub(1));
                // A pointer resting over the list does not take the choice from the arrow
                // keys; one moving over a row does.
                let pointer_moved = ui.input(|input| input.pointer.delta() != egui::Vec2::ZERO);
                if focused && listed > 0 {
                    ui.input_mut(|input| {
                        if input.consume_key(Modifiers::NONE, Key::ArrowDown) {
                            choice = (choice + 1) % listed;
                        }
                        if input.consume_key(Modifiers::NONE, Key::ArrowUp) {
                            choice = (choice + listed - 1) % listed;
                        }
                        // Shift+Enter still starts a new line, and Shift+Tab moves back.
                        if take_plain(input, Key::Enter) || take_plain(input, Key::Tab) {
                            if matches.is_empty() {
                                pick_file = Some(files[choice]);
                            } else {
                                action.pick_prompt = Some(matches[choice]);
                            }
                        }
                    });
                }
                if focused && props.command.is_some() && props.text.is_empty() {
                    action.drop_command =
                        ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Backspace));
                }
                if focused {
                    // Text pasted with this keystroke went into the field: a picture that
                    // came along with it, as spreadsheets put one beside copied cells, is
                    // not attached as well.
                    let pasted_text_id = edit_id.with("pasted-text");
                    // Files copied in a file manager come with their names as text: the
                    // files go along instead, and no picture of their icons either.
                    if ui.input(|input| {
                        input
                            .events
                            .iter()
                            .any(|event| matches!(event, egui::Event::Paste(_)))
                    }) {
                        action.paste_files = crate::platform::copied::files();
                        if !action.paste_files.is_empty() {
                            ui.input_mut(|input| {
                                input
                                    .events
                                    .retain(|event| !matches!(event, egui::Event::Paste(_)))
                            });
                            let now = ui.input(|input| input.time);
                            ui.data_mut(|data| data.insert_temp(pasted_text_id, now));
                        }
                    }
                    if ui.input(|input| {
                        input.events.iter().any(
                            |event| matches!(event, egui::Event::Paste(text) if !text.is_empty()),
                        )
                    }) {
                        let now = ui.input(|input| input.time);
                        ui.data_mut(|data| data.insert_temp(pasted_text_id, now));
                    }
                    // Taken before the field sees it; with no room for another file, it
                    // goes into the field as before.
                    if props.attachments.len() < crate::domain::attachment::MAX_ATTACHMENTS {
                        action.paste_text = ui.input_mut(|input| {
                            let at = input.events.iter().position(|event| {
                                matches!(event, egui::Event::Paste(text) if long_paste(text))
                            })?;
                            match input.events.remove(at) {
                                egui::Event::Paste(text) => Some(text),
                                _ => None,
                            }
                        });
                    }
                    // The paste shortcut reaches egui only as V coming up: its press
                    // becomes the paste, or nothing when the clipboard holds no text.
                    // Command may be let go first. A V typed as a letter comes down too.
                    let typed_v_id = edit_id.with("typed-v");
                    let mut typed_v = ui.data(|data| data.get_temp(typed_v_id).unwrap_or(false));
                    let mut released = false;
                    ui.input(|input| {
                        for event in &input.events {
                            if let egui::Event::Key { key: Key::V, pressed, .. } = event {
                                released |= !*pressed && !typed_v;
                                typed_v = *pressed;
                            }
                        }
                    });
                    ui.data_mut(|data| data.insert_temp(typed_v_id, typed_v));
                    if released {
                        let now = ui.input(|input| input.time);
                        let pasted_text = ui
                            .data_mut(|data| data.remove_temp::<f64>(pasted_text_id))
                            .is_some_and(|at| now - at < 2.);
                        action.paste_image = !pasted_text;
                    }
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
                    if props.busy && !props.queued {
                        action.toggle_queue = ui.input_mut(|input| take_plain(input, Key::Tab));
                    }
                    if props.text.is_empty() && props.attachments.is_empty() && !props.busy {
                        action.edit_last = ui.input_mut(|input| {
                            input.consume_key(Modifiers::NONE, Key::ArrowUp)
                        });
                    }
                }
                if listed > 0 {
                    ui.spacing_mut().item_spacing.y = 2.;
                }
                for (row, &index) in matches.iter().enumerate() {
                    let response = prompt_row(ui, &props.prompts[index], row == choice);
                    if response.hovered() && pointer_moved {
                        choice = row;
                    }
                    if response.clicked() {
                        action.pick_prompt = Some(index);
                    }
                }
                for (row, &index) in files.iter().enumerate() {
                    let response = file_row(ui, &props.files[index], row == choice);
                    if response.hovered() && pointer_moved {
                        choice = row;
                    }
                    if response.clicked() {
                        pick_file = Some(index);
                    }
                }
                if listed > 0 {
                    ui.add_space(6.);
                    ui.spacing_mut().item_spacing.y = ui.ctx().style().spacing.item_spacing.y;
                }
                if let (Some(index), Some(at)) = (pick_file, mention) {
                    props.text.truncate(at);
                    props.text.push('@');
                    props.text.push_str(&props.files[index]);
                    props.text.push(' ');
                    action.draft_changed = true;
                    // The field takes the focus back next frame (Tab moves it on), with
                    // the cursor after the path.
                    action.picked_file = true;
                    let mut state = egui::TextEdit::load_state(ui.ctx(), edit_id).unwrap_or_default();
                    state.cursor.set_char_range(Some(egui::text::CCursorRange::one(
                        egui::text::CCursor::new(props.text.chars().count()),
                    )));
                    state.store(ui.ctx(), edit_id);
                }
                ui.data_mut(|data| data.insert_temp(choice_id, (typed, choice)));
                if let Some(name) = props.command {
                    let response = ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new(format!("/{name}  ×"))
                                    .color(ui.visuals().hyperlink_color),
                            )
                            .frame(false),
                        )
                        .tooltip(t!(
                            "随这条消息发送的快捷指令 · 点击移除",
                            "Saved prompt sent with this message · click to remove"
                        ));
                    action.drop_command |= response.clicked();
                }
                action.remove_attachment = ui.push_id(("draft-attachments", props.chat), |ui| {
                    super::attachments::show(ui, props.attachments, true)
                }).inner;
                if let Some((label, stoppable)) = props.attaching {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.weak(label);
                        if stoppable {
                            action.stop_reading = ui
                                .small_button(t!("停止", "Stop"))
                                .on_hover_text(t!(
                                    "不再等待：消息留在输入框里，发送时不带这些网页",
                                    "Stop reading links: your message stays in the box and is sent without those pages"
                                ))
                                .clicked();
                        }
                    });
                }
                for note in [
                    picture_note(props.settings, props.attachments),
                    tools_note(props.settings, props.workspace),
                ]
                .into_iter()
                .flatten()
                {
                    ui.add(egui::Label::new(egui::RichText::new(note).small().weak()).wrap());
                }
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
                    ui.add_enabled_ui(props.attaching.is_none(), |ui| {
                        action.attach = atoms::circle_button(ui, Icon::Attach, t!("添加图片或文件", "Add images or files"), 32.).clicked();
                    });
                    ui.add_enabled_ui(!props.busy, |ui| {
                        action.workspace = workspace_picker::show(ui, props.workspace, props.recent_workspaces);
                    });
                    action.instructions = instructions_button(ui, props.instructions).clicked();
                    if let Some(on) = props.web_search {
                        action.toggle_web_search = web_search_button(ui, on).clicked();
                    }
                    if let Some(on) = props.read_only {
                        action.toggle_read_only = read_only_button(ui, on).clicked();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let empty = props.text.trim().is_empty() && props.attachments.is_empty() && props.command.is_none();
                        // While a reply is written, Stop keeps its place whatever the field
                        // holds; a message can then interrupt it or wait for it.
                        if props.busy {
                            action.stop =
                                atoms::icon_button(ui, Icon::Stop, t!("停止生成", "Stop generating"), 36., true).clicked();
                            if !empty {
                                ui.add_enabled_ui(props.attaching.is_none(), |ui| {
                                    action.send |= atoms::circle_button(ui, Icon::Send, t!("打断并发送", "Interrupt and send"), 32.).clicked();
                                });
                                action.toggle_queue |= queue_button(ui, props.queued).clicked();
                            }
                        } else {
                            ui.add_enabled_ui(props.attaching.is_none() && !empty, |ui| {
                                action.send |=
                                    atoms::icon_button(ui, Icon::Send, t!("发送消息", "Send message"), 36., true)
                                        .clicked();
                            });
                        }

                        action.model = model_picker::show(ui, props.models, props.force_model_menu, props.settings);
                        if let Some(usage) = props.usage {
                            usage_label(ui, usage, props.settings.context_window(), props.spend);
                        }
                    });
                });
            });
    });

    action.send &= props.attaching.is_none();
    // Only a message there is can wait; taking one back works whatever the field holds.
    let empty =
        props.text.trim().is_empty() && props.attachments.is_empty() && props.command.is_none();
    action.toggle_queue &= props.queued || (!empty && props.attaching.is_none());
    action
}

/// How much of the model's window the latest call used, e.g. `12.3K / 200K`.
fn usage_label(
    ui: &mut egui::Ui,
    (tokens, source): (u64, crate::domain::context::UsageSource),
    window: u32,
    spend: Option<super::message::Spend>,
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
    let mut hint = tf!(
        "上下文：上次模型调用输入 {tokens} tokens（{how}），占模型上限的 {:.0}%。",
        "Context: the last model call took {tokens} tokens as input ({how}), {:.0}% of the model limit.",
        share * 100.
    );
    if let Some(spend) = spend {
        hint.push('\n');
        hint.push_str(&spend.chat_total());
    }
    ui.label(text).on_hover_text(hint);
}

pub(crate) fn compact_tokens(tokens: u64) -> String {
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
fn web_search_button(ui: &mut egui::Ui, on: bool) -> egui::Response {
    let tooltip = t!(
        "联网搜索：发送前先搜索网页，把搜索结果和排名靠前的网页随消息发给模型",
        "Web search: search the web before sending, and send the results and the top pages with the message"
    );
    toggle_button(ui, Icon::Globe, on, t!("联网搜索", "Web search"), tooltip)
}

fn read_only_button(ui: &mut egui::Ui, on: bool) -> egui::Response {
    let tooltip = t!(
        "只读：模型只能读取、搜索文件和网页，不能修改文件、运行命令或使用 MCP 工具",
        "Read-only: the model can read and search files and the web, but not change files, run commands or use MCP tools"
    );
    toggle_button(ui, Icon::Eye, on, t!("只读", "Read-only"), tooltip)
}

fn queue_button(ui: &mut egui::Ui, on: bool) -> egui::Response {
    let tooltip = t!(
        "回复结束后自动发送这条消息（Tab），不打断正在进行的回复；再点一次取消",
        "Send this message when the reply finishes (Tab), without interrupting it; click again to cancel"
    );
    toggle_button(
        ui,
        Icon::Clock,
        on,
        t!("回复后发送", "Send after reply"),
        tooltip,
    )
}

/// A round icon button while off; while on, the icon and `label` in the accent color.
fn toggle_button(
    ui: &mut egui::Ui,
    icon: Icon,
    on: bool,
    label: &str,
    tooltip: &str,
) -> egui::Response {
    if !on {
        return atoms::circle_button(ui, icon, tooltip, 32.);
    }
    let accent = ui.visuals().hyperlink_color;
    let (uri, svg) = icon.svg();
    let image = egui::Image::from_bytes(uri, svg)
        .tint(accent)
        .fit_to_exact_size(egui::vec2(18., 18.));
    ui.add(
        egui::Button::image_and_text(image, egui::RichText::new(label).color(accent))
            .frame(false)
            .min_size(egui::vec2(32., 32.)),
    )
    .on_hover_text(tooltip)
}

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

/// The saved prompts whose names hold `query`, those starting with it first; at most six.
fn prompt_matches(prompts: &[crate::domain::settings::SavedPrompt], query: &str) -> Vec<usize> {
    let query = query.to_lowercase();
    let mut matches: Vec<(bool, usize)> = prompts
        .iter()
        .enumerate()
        .filter_map(|(index, prompt)| {
            let name = prompt.name.trim().to_lowercase();
            (!name.is_empty() && name.contains(&query)).then(|| (!name.starts_with(&query), index))
        })
        .collect();
    matches.sort();
    matches
        .into_iter()
        .take(6)
        .map(|(_, index)| index)
        .collect()
}

/// Whether a key was pressed with no modifier at all, taking it if so.
fn take_plain(input: &mut egui::InputState, wanted: Key) -> bool {
    let mut taken = false;
    input.events.retain(|event| {
        let plain = matches!(event, egui::Event::Key { key, pressed: true, modifiers, .. }
            if *key == wanted && modifiers.is_none());
        taken |= plain;
        !plain
    });
    taken
}

/// The `@` being typed at the end of `text`: where it starts and what follows it, when
/// no space has followed yet and it is not in an address like `me@example.com`.
fn mention(text: &str) -> Option<(usize, &str)> {
    let at = text.rfind('@')?;
    let query = &text[at + 1..];
    let in_address = text[..at]
        .chars()
        .next_back()
        .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+'));
    (!in_address && !query.contains(char::is_whitespace)).then_some((at, query))
}

/// The files whose paths hold `query`, ignoring case: those whose name starts with it
/// first, then those whose name holds it, then the rest, shorter paths first; at most
/// six.
fn file_matches(files: &[String], query: &str) -> Vec<usize> {
    let query = query.to_lowercase();
    let mut found: Vec<(u8, usize, usize)> = files
        .iter()
        .enumerate()
        .filter_map(|(index, path)| {
            let path = path.to_lowercase();
            if !path.contains(&query) {
                return None;
            }
            let name = path.rsplit('/').next().unwrap_or(&path);
            let rank = if name.starts_with(&query) {
                0
            } else if name.contains(&query) {
                1
            } else {
                2
            };
            Some((rank, path.len(), index))
        })
        .collect();
    found.sort_unstable();
    found.into_iter().take(6).map(|(.., index)| index).collect()
}

/// One file in the `@` list: its name, then the folder it is in.
fn file_row(ui: &mut egui::Ui, path: &str, selected: bool) -> egui::Response {
    let mut job = egui::text::LayoutJob::default();
    let font = egui::TextStyle::Button.resolve(ui.style());
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    job.append(
        &format!("@{name}"),
        0.,
        egui::TextFormat::simple(font.clone(), ui.visuals().text_color()),
    );
    job.append(
        folder,
        12.,
        egui::TextFormat::simple(font, ui.visuals().weak_text_color()),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(ui.available_width() - 16.);
    ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
        ui.spacing_mut().button_padding.y = 5.;
        crate::ui::theme::quiet_selection(ui);
        ui.add(egui::SelectableLabel::new(selected, job))
    })
    .inner
}

/// One saved prompt in the `/` list: its name, then the start of its text.
fn prompt_row(
    ui: &mut egui::Ui,
    prompt: &crate::domain::settings::SavedPrompt,
    selected: bool,
) -> egui::Response {
    let mut job = egui::text::LayoutJob::default();
    let font = egui::TextStyle::Button.resolve(ui.style());
    job.append(
        &format!("/{}", prompt.name.trim()),
        0.,
        egui::TextFormat::simple(font.clone(), ui.visuals().text_color()),
    );
    let preview: String = prompt
        .prompt
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(120)
        .collect();
    job.append(
        &preview,
        12.,
        egui::TextFormat::simple(font, ui.visuals().weak_text_color()),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(ui.available_width() - 16.);
    // Full width and left aligned, like a menu.
    ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
        ui.spacing_mut().button_padding.y = 5.;
        crate::ui::theme::quiet_selection(ui);
        ui.add(egui::SelectableLabel::new(selected, job))
    })
    .inner
}
