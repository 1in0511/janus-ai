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
    /// The chats picked with Cmd (Ctrl) or Shift held, to delete together, in the order
    /// they were picked.
    pub marked: &'a mut Vec<u64>,
    /// List chats under the folder each works in, rather than by date.
    pub by_folder: bool,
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
    /// Save the chat as a page to read in a browser, print or send.
    ExportPage(u64),
    Delete(u64),
    /// Delete the chats picked together.
    DeleteMany(Vec<u64>),
    /// A new chat in this folder, the one a chat works in.
    NewChatIn(std::path::PathBuf),
    /// List chats by folder, or by date again.
    ByFolder(bool),
}

/// The chats the sidebar lists, in its order: the search matches while there is a
/// search, otherwise every chat with something in it; pinned ones first, each part
/// newest first. By folder, the others go together by the folder they work in, the
/// folder used most recently first.
pub(crate) fn listed<'a>(
    chats: &'a [Chat],
    matches: Option<&[u64]>,
    by_folder: bool,
) -> Vec<&'a Chat> {
    let matches: Option<std::collections::HashSet<u64>> =
        matches.map(|matches| matches.iter().copied().collect());
    let mut listed: Vec<_> = chats
        .iter()
        .filter(|c| {
            !c.is_blank()
                && matches
                    .as_ref()
                    .is_none_or(|matches| matches.contains(&c.id))
        })
        .collect();
    listed.sort_by_key(|chat| (!chat.pinned, std::cmp::Reverse(chat.updated_at)));
    if by_folder {
        // Newest first already, so a folder's first chat is its latest.
        let mut rank = std::collections::HashMap::new();
        for chat in listed.iter().filter(|chat| !chat.pinned) {
            let next = rank.len();
            rank.entry(chat.workspace.as_deref()).or_insert(next);
        }
        // Stable: pinned chats (no rank) stay first and every folder's chats newest
        // first.
        listed.sort_by_cached_key(|chat| (!chat.pinned).then(|| rank[&chat.workspace.as_deref()]));
    }
    listed
}

/// What a run of chats in the sidebar goes under: a time, or a folder (none for chats
/// without one).
#[derive(Clone, Copy, PartialEq, Hash)]
enum Heading<'a> {
    Time(Group),
    Folder(Option<&'a std::path::Path>),
}

/// Folder headings by the folder's name, with its parent's where two listed folders
/// share a name.
fn folder_names<'a>(chats: &[&'a Chat]) -> std::collections::HashMap<&'a std::path::Path, String> {
    let folders: std::collections::BTreeSet<&std::path::Path> = chats
        .iter()
        .filter_map(|chat| chat.workspace.as_deref())
        .collect();
    let name = |folder: &std::path::Path| {
        folder
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| janus::paths::plain(folder).display().to_string())
    };
    let named: Vec<_> = folders
        .into_iter()
        .map(|folder| (folder, name(folder)))
        .collect();
    let mut uses = std::collections::HashMap::new();
    for (_, name) in &named {
        *uses.entry(name.as_str()).or_insert(0) += 1;
    }
    named
        .iter()
        .map(|(folder, name)| {
            let parent = folder.parent().and_then(|parent| parent.file_name());
            let label = match parent {
                Some(parent) if uses[name.as_str()] > 1 => {
                    format!("{}/{name}", parent.to_string_lossy())
                }
                _ => name.clone(),
            };
            (*folder, label)
        })
        .collect()
}

/// Where a chat goes in the sidebar: pinned, by how recent it is, then by month this
/// year and by year before, all by the days of this computer's clock.
#[derive(Clone, Copy, PartialEq, Hash)]
enum Group {
    Pinned,
    Today,
    Week,
    Month,
    InMonth(i64, i64),
    InYear(i64),
}

impl Group {
    /// `offset` is how many seconds the computer's clock is ahead of UTC.
    fn of(chat: &Chat, now: u64, offset: i64) -> Self {
        let day = |time: u64| (time as i64).saturating_add(offset).div_euclid(86_400);
        let (today, updated) = (day(now), day(chat.updated_at));
        let days = today - updated;
        if chat.pinned {
            Group::Pinned
        } else if days <= 0 {
            Group::Today
        } else if days < 7 {
            Group::Week
        } else if days < 30 {
            Group::Month
        } else {
            let (year, month, _) = crate::domain::date::civil(updated);
            let (this_year, ..) = crate::domain::date::civil(today);
            if year == this_year {
                Group::InMonth(year, month)
            } else {
                Group::InYear(year)
            }
        }
    }

    fn label(self) -> String {
        const MONTHS: [&str; 12] = [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ];
        match self {
            Group::Pinned => t!("已置顶", "Pinned").into(),
            Group::Today => t!("今天", "Today").into(),
            Group::Week => t!("最近一周", "Last 7 days").into(),
            Group::Month => t!("最近 30 天", "Last 30 days").into(),
            Group::InMonth(year, month) => {
                let name = MONTHS[(month as usize).clamp(1, 12) - 1];
                tf!("{year} 年 {month} 月", "{name} {year}")
            }
            Group::InYear(year) => tf!("{year} 年", "{year}"),
        }
    }
}

/// A heading over chats, with a menu to list them the other way and, over a folder's
/// chats, to start a new one there.
fn heading_label(
    ui: &mut egui::Ui,
    heading: Heading<'_>,
    names: &std::collections::HashMap<&std::path::Path, String>,
    by_folder: bool,
    height: f32,
) -> Option<Action> {
    let label = match heading {
        Heading::Time(group) => group.label(),
        Heading::Folder(Some(folder)) => names.get(folder).cloned().unwrap_or_default(),
        Heading::Folder(None) => t!("没有文件夹", "No folder").into(),
    };
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::hover(),
    );
    // Its own id, unlike one by its place, so that a menu opened on it stays its own
    // while the list scrolls or changes under it.
    let mut response = ui.interact(
        rect,
        egui::Id::new(("chat-heading", heading)),
        egui::Sense::click(),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &label));
    if ui.is_rect_visible(rect) {
        let text = egui::WidgetText::from(RichText::new(label).small().weak()).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            rect.width(),
            egui::TextStyle::Small,
        );
        ui.painter()
            .galley(rect.left_top(), text, ui.visuals().weak_text_color());
    }
    if let Heading::Folder(Some(folder)) = heading {
        response = response.on_hover_ui(|ui| {
            ui.label(janus::paths::plain(folder).display().to_string());
        });
    }
    let mut items = vec![if by_folder {
        MenuItem::new(t!("按时间分组", "Group by date"), Icon::Clock)
    } else {
        MenuItem::new(t!("按文件夹分组", "Group by folder"), Icon::Folder)
    }];
    if let Heading::Folder(Some(_)) = heading {
        items.push(MenuItem::new(
            t!("在此文件夹新建对话", "New chat in this folder"),
            Icon::New,
        ));
    }
    match atoms::context_menu(ui, &response, &items) {
        Some(0) => Some(Action::ByFolder(!by_folder)),
        Some(_) => match heading {
            Heading::Folder(Some(folder)) => Some(Action::NewChatIn(folder.to_path_buf())),
            _ => None,
        },
        None => None,
    }
}

/// Height of a chat's row in the sidebar, at the least: larger text makes rows taller.
const ROW_HEIGHT: f32 = 36.;

/// Space above a heading in the sidebar.
const HEADING_GAP: f32 = 10.;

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
            if atoms::nav_button(ui, Icon::New, t!("新建对话", "New chat"), false).clicked() {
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
            let chats = listed(state.chats, state.matches, state.by_folder);
            let names = if state.by_folder {
                folder_names(&chats)
            } else {
                Default::default()
            };
            // Only chats in the list stay picked, so a delete takes no chat out of view.
            state
                .marked
                .retain(|id| chats.iter().any(|chat| chat.id == *id));
            // What can be done with the picked chats, there to be seen rather than only
            // in their menu.
            if !state.marked.is_empty() {
                let row = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
                ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Center), |ui| {
                    ui.label(
                        RichText::new(tf!("已选 {} 个", "{} selected", state.marked.len()))
                            .small()
                            .weak(),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 2.;
                        let cancel = egui::Button::new(RichText::new(t!("取消", "Cancel")).small())
                            .frame(false);
                        if ui.add(cancel).clicked() {
                            state.marked.clear();
                        }
                        let delete = egui::Button::new(
                            RichText::new(t!("删除", "Delete"))
                                .small()
                                .color(ui.visuals().error_fg_color),
                        )
                        .frame(false);
                        if ui.add(delete).clicked() {
                            action = Some(Action::DeleteMany(state.marked.clone()));
                        }
                    });
                });
                ui.add_space(4.);
            }
            if chats.is_empty() && state.matches.is_some() {
                ui.add_space(10.);
                ui.label(
                    RichText::new(t!("没有匹配的对话", "No matching chats"))
                        .small()
                        .weak(),
                );
            }

            scroll::show(ui, "chat-history", ScrollArea::vertical(), |ui| {
                let now = now();
                let offset = crate::domain::date::utc_offset();
                let mut previous_heading = None;
                // Every row is one height, so that rows out of view only take their
                // space and thousands of chats (an imported history) cost little each
                // frame.
                let row_height = ROW_HEIGHT.max(
                    ui.text_style_height(&egui::TextStyle::Button)
                        + 2. * ui.spacing().button_padding.y,
                );
                let visible = ui.clip_rect();
                let step = row_height + ui.spacing().item_spacing.y;
                // A heading is one line of small text, which is as high as any.
                let heading_height = egui::WidgetText::from(RichText::new(" ").small())
                    .into_galley(
                        ui,
                        Some(egui::TextWrapMode::Truncate),
                        f32::INFINITY,
                        egui::TextStyle::Small,
                    )
                    .size()
                    .y;
                let mut skipped = 0.;
                for (place, chat) in chats.iter().enumerate() {
                    let id = chat.id;
                    let title = &chat.title;
                    let group = Group::of(chat, now, offset);
                    let heading = if state.by_folder && group != Group::Pinned {
                        Heading::Folder(chat.workspace.as_deref())
                    } else {
                        Heading::Time(group)
                    };
                    if previous_heading != Some(heading) {
                        previous_heading = Some(heading);
                        // Out of view, a heading only takes its space too, as there can
                        // be one for every folder.
                        let top = ui.cursor().top() + skipped + HEADING_GAP;
                        if top + heading_height < visible.top() || top > visible.bottom() {
                            skipped += HEADING_GAP + heading_height + ui.spacing().item_spacing.y;
                        } else {
                            ui.add_space(std::mem::take(&mut skipped));
                            ui.add_space(HEADING_GAP);
                            if let Some(chosen) =
                                heading_label(ui, heading, &names, state.by_folder, heading_height)
                            {
                                action = Some(chosen);
                            }
                        }
                    }
                    let top = ui.cursor().top() + skipped;
                    let selected = state.page == Page::Chat && state.selected == Some(id);
                    if (top + row_height < visible.top() || top > visible.bottom()) && !selected {
                        skipped += step;
                        continue;
                    }
                    ui.add_space(std::mem::take(&mut skipped));
                    // While chats are picked, they are the ones shown as chosen.
                    let shown = if state.marked.is_empty() {
                        selected
                    } else {
                        state.marked.contains(&id)
                    };
                    let response = row(ui, id, title, shown, row_height);
                    if response.clicked() {
                        let modifiers = ui.input(|input| input.modifiers);
                        let open = state.selected.filter(|_| state.page == Page::Chat);
                        if modifiers.shift {
                            // From the chat picked first, which stays first.
                            let anchor = state.marked.first().copied().or(open);
                            let from = anchor
                                .and_then(|anchor| chats.iter().position(|c| c.id == anchor))
                                .unwrap_or(place);
                            let (low, high) = (from.min(place), from.max(place));
                            *state.marked = chats[low..=high].iter().map(|c| c.id).collect();
                            if from > place {
                                state.marked.reverse();
                            }
                        } else if modifiers.command {
                            // The chat open is picked with the first one, as a file
                            // manager keeps the file chosen when another is added.
                            if state.marked.is_empty()
                                && let Some(open) = open.filter(|open| *open != id)
                                && chats.iter().any(|c| c.id == open)
                            {
                                state.marked.push(open);
                            }
                            if let Some(at) = state.marked.iter().position(|m| *m == id) {
                                state.marked.remove(at);
                            } else {
                                state.marked.push(id);
                            }
                        } else {
                            state.marked.clear();
                            action = Some(Action::Select(id));
                        }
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
                    let mut items = vec![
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
                        MenuItem::new(t!("导出为网页…", "Export as web page…"), Icon::Document),
                        MenuItem::new(t!("删除对话", "Delete chat"), Icon::Trash).destructive(),
                    ];
                    if chat.workspace.is_some() {
                        items.insert(
                            0,
                            MenuItem::new(
                                t!("在此文件夹新建对话", "New chat in this folder"),
                                Icon::New,
                            ),
                        );
                    }
                    // The same items whether or not the first one is there.
                    let shift = usize::from(chat.workspace.is_some());
                    if state.marked.len() > 1 && state.marked.contains(&id) {
                        let label = tf!("删除 {} 个对话", "Delete {} chats", state.marked.len());
                        let items = [MenuItem::new(&label, Icon::Trash).destructive()];
                        if atoms::context_menu(ui, &response, &items) == Some(0) {
                            action = Some(Action::DeleteMany(state.marked.clone()));
                        }
                    } else {
                        match atoms::context_menu(ui, &response, &items) {
                            Some(0) if shift == 1 => {
                                action = chat.workspace.clone().map(Action::NewChatIn);
                            }
                            Some(index) => match index - shift {
                                0 => action = Some(Action::Rename(id, title.clone())),
                                1 => action = Some(Action::Pin(id, !chat.pinned)),
                                2 => action = Some(Action::CopyMarkdown(id)),
                                3 => action = Some(Action::ExportMarkdown(id)),
                                4 => action = Some(Action::ExportPage(id)),
                                5 => action = Some(Action::Delete(id)),
                                _ => {}
                            },
                            None => {}
                        }
                    }
                    // The title, the folder the chat works in, and what is going on, put
                    // together only for the row under the pointer.
                    if response.hovered() {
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
                }
                ui.add_space(skipped);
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

/// A chat's row. Its id follows the chat, not its place in the list: rows scrolled out
/// of view are skipped, and a click or a menu on one row must stay with its chat as
/// rows above it come and go.
fn row(ui: &mut egui::Ui, chat: u64, title: &str, selected: bool, height: f32) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::hover(),
    );
    let response = ui.interact(
        rect,
        egui::Id::new(("chat-row", chat)),
        egui::Sense::click(),
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), selected, title)
    });
    if ui.is_rect_visible(rect) {
        let visuals = ui.style().interact(&response);
        let (fill, color) = if selected {
            (
                theme::palette(ui.ctx()).pressed,
                ui.visuals().selection.stroke.color,
            )
        } else {
            (visuals.weak_bg_fill, visuals.text_color())
        };
        ui.painter()
            .rect_filled(rect, theme::palette(ui.ctx()).radius, fill);
        let padding = ui.spacing().button_padding.x;
        let text = egui::WidgetText::from(title).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            rect.width() - 2. * padding,
            egui::TextStyle::Button,
        );
        let top = rect.center().y - text.size().y / 2.;
        ui.painter()
            .galley(egui::pos2(rect.left() + padding, top), text, color);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_leaves_out_the_empty_new_chat() {
        let blank = Chat::new(1);
        let mut used = Chat::new(2);
        used.messages.push(crate::domain::Message::text(
            crate::domain::Role::User,
            "hi",
        ));
        let chats = [blank, used];
        let ids = |listed: Vec<&Chat>| listed.iter().map(|chat| chat.id).collect::<Vec<_>>();
        assert_eq!(ids(listed(&chats, None, false)), [2]);
        assert_eq!(ids(listed(&chats, Some(&[1, 2]), false)), [2]);
        assert!(listed(&chats, Some(&[3]), false).is_empty());
    }

    #[test]
    fn older_chats_are_grouped_by_month_this_year_and_by_year_before() {
        // 2026-12-12 12:00 UTC.
        let now = 20_799 * 86_400 + 43_200;
        let at = |days_ago: u64, pinned: bool| {
            let mut chat = Chat::new(1);
            chat.updated_at = now - days_ago * 86_400;
            chat.pinned = pinned;
            Group::of(&chat, now, 0).label()
        };
        assert_eq!(at(400, true), "已置顶");
        assert_eq!(at(0, false), "今天");
        assert_eq!(at(3, false), "最近一周");
        assert_eq!(at(20, false), "最近 30 天");
        assert_eq!(at(45, false), "2026 年 10 月");
        assert_eq!(at(340, false), "2026 年 1 月");
        assert_eq!(at(400, false), "2025 年");
        crate::i18n::english_on_this_thread(true);
        let english = (at(45, false), at(800, false));
        crate::i18n::english_on_this_thread(false);
        assert_eq!(english, ("October 2026".into(), "2024".into()));
        // In China, eight hours ahead: 01:00 on 12 December there, and a chat from
        // 23:00 the day before is not today's; one from 1 November at 01:00 there,
        // still 31 October in UTC, is November's.
        let now = 20_799 * 86_400 + 3_600 - 8 * 3_600;
        let mut chat = Chat::new(1);
        chat.updated_at = now - 2 * 3_600;
        assert!(Group::of(&chat, now, 8 * 3_600) == Group::Week);
        assert!(Group::of(&chat, now, 0) == Group::Today);
        chat.updated_at = 20_758 * 86_400 + 3_600 - 8 * 3_600;
        assert!(Group::of(&chat, now, 8 * 3_600) == Group::InMonth(2026, 11));
        assert!(Group::of(&chat, now, 0) == Group::InMonth(2026, 10));
    }
}
