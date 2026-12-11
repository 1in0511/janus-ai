use crate::{
    domain::{Chat, now},
    ui::{
        atoms::{self, Icon, MenuItem, TooltipExt},
        layout::scroll,
        pages::Page,
        theme,
    },
};
use eframe::egui::{self, Align, Frame, Layout, RichText, ScrollArea};

const BUTTON_GAP: f32 = 4.;

/// Focuses the chat search, opening the sidebar first.
pub(crate) const SEARCH_SHORTCUT: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::K);
/// Set in temporary data to focus the search field on its next frame.
pub(crate) const FOCUS_SEARCH: &str = "focus-chat-search";

pub(crate) struct SidebarState<'a> {
    pub chats: &'a [Chat],
    pub selected: Option<u64>,
    pub page: Page,
    pub open: bool,
    /// What each chat with something going on shows at the end of its row.
    pub activity: &'a std::collections::HashMap<u64, Activity>,
    pub search: &'a mut String,
    /// The chats that match the search, while there is one.
    pub matches: Option<&'a [u64]>,
    /// Set to the search field while it has keyboard focus, for Escape to clear it.
    pub search_focus: &'a mut Option<egui::Id>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Activity {
    /// A reply is being written.
    Running,
    /// A question or approval waits for the user.
    Waiting,
    /// A reply finished while the chat was not in view.
    Unseen,
}

pub(crate) enum Action {
    NewChat,
    Settings,
    Select(u64),
    Rename(u64, String),
    /// Keeps the chat at the top, or lets it go back among the others.
    Pin(u64, bool),
    CopyMarkdown(u64),
    ExportMarkdown(u64),
    Delete(u64),
}

/// The chats the sidebar lists, in its order: the search matches while there is a
/// search, otherwise every chat with something in it; pinned ones first, each part
/// newest first.
pub(crate) fn listed<'a>(chats: &'a [Chat], matches: Option<&[u64]>) -> Vec<&'a Chat> {
    let mut listed: Vec<_> = chats
        .iter()
        .filter(|c| match matches {
            Some(matches) => matches.contains(&c.id),
            None => !c.messages.is_empty() || c.workspace.is_some() || !c.draft.is_empty(),
        })
        .collect();
    listed.sort_by_key(|chat| (!chat.pinned, std::cmp::Reverse(chat.updated_at)));
    listed
}

pub(crate) fn show(
    context: &egui::Context,
    openness: f32,
    state: SidebarState<'_>,
) -> Option<Action> {
    let mut action = None;

    if openness <= 0. {
        return None;
    }
    let sidebar = egui::SidePanel::left("chats")
        .exact_width(theme::SIDEBAR_WIDTH * openness)
        .resizable(false)
        .show_separator_line(false)
        .frame(Frame::NONE.fill(theme::palette(context).sidebar))
        .show(context, |ui| {
            let content_rect = egui::Rect::from_min_size(
                ui.max_rect().min + egui::vec2(12. * openness, 8.),
                egui::vec2(168., (ui.available_height() - 16.).max(0.)),
            );
            let mut content = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("sidebar-content")
                    .max_rect(content_rect)
                    .layout(Layout::top_down(Align::Min)),
            );
            content.multiply_opacity(openness);
            if !state.open {
                content.disable();
            }
            let ui = &mut content;
            ui.spacing_mut().item_spacing.y = BUTTON_GAP;
            if atoms::nav_button(ui, Icon::New, t!("新对话", "New chat"), false).clicked() {
                action = Some(Action::NewChat);
            }
            if atoms::nav_button(
                ui,
                Icon::Settings,
                t!("设置", "Settings"),
                state.page == Page::Settings,
            )
            .clicked()
            {
                action = Some(Action::Settings);
            }
            ui.add_space(12.);
            Frame::NONE
                .fill(theme::palette(ui.ctx()).input)
                .corner_radius(theme::palette(ui.ctx()).radius)
                .inner_margin(egui::Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    // One row high: a right-to-left layout would otherwise take all the
                    // height left and push the chats out of view.
                    let row = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
                    ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
                        if state.search.is_empty() {
                            ui.weak(ui.ctx().format_shortcut(&SEARCH_SHORTCUT));
                        }
                        let field = ui.add(
                            egui::TextEdit::singleline(state.search)
                                .id_salt("chat-search")
                                .hint_text(t!("搜索对话", "Search chats"))
                                .frame(false)
                                .desired_width(ui.available_width()),
                        );
                        if ui.ctx().data_mut(|data| {
                            data.remove_temp::<bool>(egui::Id::new(FOCUS_SEARCH))
                                .is_some()
                        }) {
                            field.request_focus();
                        }
                        *state.search_focus = field.has_focus().then_some(field.id);
                    });
                });
            ui.add_space(8.);
            let chats = listed(state.chats, state.matches);
            if chats.is_empty() && state.matches.is_some() {
                ui.add_space(10.);
                ui.label(
                    RichText::new(t!("没有匹配的对话", "No matching chats"))
                        .small()
                        .weak(),
                );
            }

            scroll::show(ui, "chat-history", ScrollArea::vertical(), |ui| {
                let mut previous_group = "";
                for chat in &chats {
                    let id = chat.id;
                    let title = &chat.title;
                    let group = if chat.pinned {
                        t!("已置顶", "Pinned")
                    } else if now().saturating_sub(chat.updated_at) < 86_400 {
                        t!("今天", "Today")
                    } else if now().saturating_sub(chat.updated_at) < 604_800 {
                        t!("最近一周", "Last 7 days")
                    } else {
                        t!("更早", "Earlier")
                    };
                    if group != previous_group {
                        ui.add_space(10.);
                        ui.label(RichText::new(group).small().weak());
                        previous_group = group;
                    }
                    let selected = state.page == Page::Chat && state.selected == Some(id);
                    let response = ui.add(
                        egui::Button::new(title.as_str())
                            .min_size(egui::vec2(ui.available_width(), 36.))
                            .selected(selected)
                            .truncate()
                            .corner_radius(theme::palette(ui.ctx()).radius)
                            .stroke(egui::Stroke::NONE),
                    );
                    if response.clicked() {
                        action = Some(Action::Select(id));
                    }
                    let activity = state.activity.get(&id).copied();
                    if let Some(activity) = activity {
                        let color = match activity {
                            Activity::Running => {
                                // A slow pulse, so a running reply reads as alive.
                                let time = ui.input(|input| input.time) as f32;
                                ui.ctx()
                                    .request_repaint_after(std::time::Duration::from_millis(50));
                                ui.visuals()
                                    .text_color()
                                    .gamma_multiply(0.45 + 0.55 * (0.5 + 0.5 * (time * 3.).sin()))
                            }
                            Activity::Waiting => egui::Color32::from_rgb(235, 140, 0),
                            Activity::Unseen => ui.visuals().hyperlink_color,
                        };
                        ui.painter().circle_filled(
                            response.rect.right_center() - egui::vec2(9., 0.),
                            3.,
                            color,
                        );
                    }
                    match atoms::context_menu(
                        ui,
                        &response,
                        &[
                            MenuItem::new(t!("重命名", "Rename"), Icon::Edit),
                            if chat.pinned {
                                MenuItem::new(t!("取消置顶", "Unpin"), Icon::Pin)
                            } else {
                                MenuItem::new(t!("置顶", "Pin"), Icon::Pin)
                            },
                            MenuItem::new(t!("复制为 Markdown", "Copy as Markdown"), Icon::Copy),
                            MenuItem::new(
                                t!("导出为 Markdown…", "Export as Markdown…"),
                                Icon::Document,
                            ),
                            MenuItem::new(t!("删除对话", "Delete chat"), Icon::Trash).destructive(),
                        ],
                    ) {
                        Some(0) => action = Some(Action::Rename(id, title.clone())),
                        Some(1) => action = Some(Action::Pin(id, !chat.pinned)),
                        Some(2) => action = Some(Action::CopyMarkdown(id)),
                        Some(3) => action = Some(Action::ExportMarkdown(id)),
                        Some(4) => action = Some(Action::Delete(id)),
                        _ => {}
                    }
                    // The title, the folder the chat works in, and what is going on.
                    let mut tooltip = title.clone();
                    if let Some(workspace) = &chat.workspace {
                        tooltip.push('\n');
                        tooltip.push_str(&workspace.display().to_string());
                    }
                    if let Some(activity) = activity {
                        tooltip.push('\n');
                        tooltip.push_str(match activity {
                            Activity::Running => t!("正在回复", "Replying"),
                            Activity::Waiting => t!("等待你的回答", "Waiting for you"),
                            Activity::Unseen => t!("有新回复", "New reply"),
                        });
                    }
                    response.tooltip(tooltip);
                }
            });
        });
    let rect = sidebar.response.rect;
    let separator_width = context.pixels_per_point().recip();
    let separator = egui::Rect::from_min_max(
        egui::pos2(rect.right() - separator_width, context.screen_rect().top()),
        rect.right_bottom(),
    );
    let separator_color = theme::palette(context).neutral(224);
    context
        .layer_painter(egui::LayerId::background())
        .rect_filled(separator, 0., separator_color.gamma_multiply(openness));

    action
}
