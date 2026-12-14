//! The find bar over a conversation: Cmd+F (Ctrl+F) opens it, Enter steps to the
//! next earlier message that holds the text, Shift+Enter to the next later one.
use crate::{
    domain::{Chat, Message, Role},
    ui::{
        atoms::{self, Icon},
        content, theme,
    },
};
use eframe::egui::{self, Key, Modifiers};
use std::sync::Arc;

pub(crate) struct Find {
    pub chat: u64,
    query: String,
    /// Index into `matches` of the message shown.
    current: usize,
    /// Positions of the messages holding the query, oldest first, and what they were
    /// counted for: the query and the chat's revision.
    matches: Vec<usize>,
    counted: Option<(String, u64, usize)>,
    /// Per message, whether it holds the query and the revision and length it was
    /// checked at, so a streaming reply does not rescan the whole chat every frame.
    checked: Vec<(Option<u64>, usize, bool)>,
    /// Per message, the text it shows and the revision and length it was taken at, so
    /// typing in the bar does not read every reply's Markdown again at each key.
    shown: Vec<(Option<u64>, usize, Arc<str>)>,
    focus: bool,
    scroll: bool,
}

impl Find {
    pub(crate) fn new(chat: u64) -> Self {
        Self {
            chat,
            query: String::new(),
            current: 0,
            matches: Vec::new(),
            counted: None,
            checked: Vec::new(),
            shown: Vec::new(),
            focus: true,
            scroll: false,
        }
    }

    /// A bar already looking for `query`, as when the chat was opened from a search;
    /// the cursor stays where it was.
    pub(crate) fn searching(chat: u64, query: &str) -> Self {
        Self {
            query: query.to_owned(),
            focus: false,
            ..Self::new(chat)
        }
    }

    /// Puts the cursor back in the field, with its text selected.
    pub(crate) fn focus(&mut self) {
        self.focus = true;
    }

    fn count(&mut self, chat: &Chat) {
        let query = self.query.trim();
        let key = (query.to_owned(), chat.revision(), chat.messages.len());
        if self.counted.as_ref() == Some(&key) {
            return;
        }
        let changed = self
            .counted
            .as_ref()
            .is_none_or(|(counted, ..)| counted != query);
        // Typed on, a query is found only in messages that held what it was before, so
        // the others are not read again: a long chat took a noticeable while each key.
        let narrowed = changed
            && self.counted.as_ref().is_some_and(|(counted, ..)| {
                !counted.is_empty()
                    && query
                        .to_ascii_lowercase()
                        .contains(&counted.to_ascii_lowercase())
            });
        if narrowed {
            for (_, length, holds) in &mut self.checked {
                if *holds {
                    *length = usize::MAX;
                }
            }
        } else if changed || query.is_empty() {
            self.checked.clear();
        }
        if !query.is_empty() {
            self.checked.truncate(chat.messages.len());
            self.shown.truncate(chat.messages.len());
            for (position, message) in chat.messages.iter().enumerate() {
                let revision = chat.revisions.messages.get(&position).copied();
                let length = message.content.len();
                if let Some(&(r, l, _)) = self.checked.get(position)
                    && (r, l) == (revision, length)
                {
                    continue;
                }
                let shown = shown_text(&mut self.shown, position, revision, message);
                let holds = content::find::occurrences(&shown, query).next().is_some();
                let entry = (revision, length, holds);
                match self.checked.get_mut(position) {
                    Some(checked) => *checked = entry,
                    None => self.checked.push(entry),
                }
            }
        }
        self.matches = self
            .checked
            .iter()
            .enumerate()
            .filter(|(_, (.., holds))| *holds)
            .map(|(position, _)| position)
            .collect();
        if changed {
            // A new query starts from the newest message, where the reader usually is.
            self.current = self.matches.len().saturating_sub(1);
            self.scroll = !self.matches.is_empty();
        } else {
            self.current = self.current.min(self.matches.len().saturating_sub(1));
        }
        self.counted = Some(key);
    }

    fn step(&mut self, earlier: bool) {
        let count = self.matches.len();
        if count == 0 {
            return;
        }
        self.current = if earlier {
            (self.current + count - 1) % count
        } else {
            (self.current + 1) % count
        };
        self.scroll = true;
    }
}

/// The message to show, and whether to scroll to it this frame.
pub(super) struct Target {
    pub position: usize,
    pub scroll: bool,
}

/// Draws the bar at the top right of `page` and returns the message to show; `None`
/// also when the bar was closed, which `find` then says.
pub(super) fn show(
    ui: &egui::Ui,
    page: egui::Rect,
    chat: &Chat,
    find: &mut Option<Find>,
) -> Option<Target> {
    let Some(state) = find.as_mut().filter(|state| state.chat == chat.id) else {
        content::find::set(ui.ctx(), None);
        return None;
    };
    state.count(chat);
    let mut close = false;
    if ui.input_mut(|input| input.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::G)) {
        state.step(false);
    } else if ui.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::G)) {
        state.step(true);
    }
    let width = 340.;
    egui::Area::new(egui::Id::new(("find-in-chat", chat.id)))
        .order(egui::Order::Foreground)
        .fixed_pos(egui::pos2(
            (page.right() - width - 20.).max(page.left()),
            page.top() + 10.,
        ))
        .show(ui.ctx(), |ui| {
            theme::floating_frame(ui.ctx())
                .inner_margin(egui::Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.set_width(width - 20.);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.;
                        let field = ui.add(
                            egui::TextEdit::singleline(&mut state.query)
                                .hint_text(t!("在对话中查找", "Find in chat"))
                                .frame(false)
                                .desired_width(width - 170.),
                        );
                        if std::mem::take(&mut state.focus) {
                            field.request_focus();
                            if let Some(mut text) = egui::TextEdit::load_state(ui.ctx(), field.id) {
                                text.cursor
                                    .set_char_range(Some(egui::text::CCursorRange::two(
                                        egui::text::CCursor::new(0),
                                        egui::text::CCursor::new(state.query.chars().count()),
                                    )));
                                text.store(ui.ctx(), field.id);
                            }
                        }
                        if field.changed() {
                            state.count(chat);
                        }
                        if field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
                            state.step(!ui.input(|input| input.modifiers.shift));
                            field.request_focus();
                        }
                        let colors = theme::palette(ui.ctx());
                        let label = if state.query.trim().is_empty() {
                            String::new()
                        } else if state.matches.is_empty() {
                            t!("无结果", "No results").to_owned()
                        } else {
                            format!("{}/{}", state.current + 1, state.matches.len())
                        };
                        ui.add_sized(
                            egui::vec2(56., 24.),
                            egui::Label::new(egui::RichText::new(label).color(colors.muted)),
                        );
                        ui.add_enabled_ui(!state.matches.is_empty(), |ui| {
                            if atoms::action_button(ui, Icon::ChevronUp, t!("上一个", "Previous"))
                                .clicked()
                            {
                                state.step(true);
                            }
                            if atoms::action_button(ui, Icon::ChevronDown, t!("下一个", "Next"))
                                .clicked()
                            {
                                state.step(false);
                            }
                        });
                        close = atoms::action_button(ui, Icon::Close, t!("关闭查找", "Close find"))
                            .clicked();
                    });
                });
        });
    if close {
        *find = None;
        content::find::set(ui.ctx(), None);
        return None;
    }
    content::find::set(ui.ctx(), Some(&state.query));
    let position = *state.matches.get(state.current)?;
    Some(Target {
        position,
        scroll: std::mem::take(&mut state.scroll),
    })
}

/// The text the message at `position` shows, a reply's without its Markdown, kept in
/// `shown` for the revision and length it was taken at.
fn shown_text(
    shown: &mut Vec<(Option<u64>, usize, Arc<str>)>,
    position: usize,
    revision: Option<u64>,
    message: &Message,
) -> Arc<str> {
    let length = message.content.len();
    if let Some((r, l, text)) = shown.get(position)
        && (*r, *l) == (revision, length)
    {
        return text.clone();
    }
    let text: Arc<str> = match message.role {
        Role::Assistant => content::shown_text(&message.content).into(),
        _ => message.content.as_str().into(),
    };
    if shown.len() <= position {
        shown.resize(position + 1, (None, usize::MAX, Arc::from("")));
    }
    shown[position] = (revision, length, text.clone());
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_follow_a_streaming_reply_and_a_new_query() {
        let mut chat = Chat::new(1);
        chat.begin("where is the needle".into());
        chat.append_answer("nothing here");
        chat.begin("still looking".into());
        let mut find = Find::searching(1, "needle");
        find.count(&chat);
        assert_eq!(find.matches, [0]);
        // The reply being written gains the text.
        chat.append_answer("found the Needle");
        find.count(&chat);
        assert_eq!(find.matches, [0, 3]);
        // A changed query rechecks every message.
        find.query = "looking".into();
        find.count(&chat);
        assert_eq!(find.matches, [2]);
        find.query.clear();
        find.count(&chat);
        assert!(find.matches.is_empty());
    }

    #[test]
    fn a_query_typed_on_reads_again_only_the_messages_that_held_it() {
        let mut chat = Chat::new(1);
        chat.begin("where is the needle".into());
        chat.append_answer("a Needle found");
        chat.begin("still looking".into());
        let mut find = Find::searching(1, "need");
        find.count(&chat);
        assert_eq!(find.matches, [0, 1]);
        // The text kept for message 2 changes behind its revision, standing in for a
        // count of the messages read: typed on, the query does not read it.
        find.shown[2].2 = "still looking for needles".into();
        find.query = "Needle".into();
        find.count(&chat);
        assert_eq!(find.matches, [0, 1]);
        find.query = "needle f".into();
        find.count(&chat);
        assert_eq!(find.matches, [1]);
        // A shorter query reads every message again.
        find.query = "needle".into();
        find.count(&chat);
        assert_eq!(find.matches, [0, 1, 2]);
    }

    #[test]
    fn replies_are_searched_in_the_text_they_show() {
        let mut chat = Chat::new(1);
        chat.begin("see **this** at https://example.com".into());
        chat.append_answer("**Bold** text with [a link](https://example.com/page).");
        let mut find = Find::searching(1, "bold text");
        find.count(&chat);
        assert_eq!(find.matches, [1]);
        // A link's address is not shown in a reply, but a message is shown as written.
        find.query = "example.com".into();
        find.count(&chat);
        assert_eq!(find.matches, [0]);
        find.query = "**this**".into();
        find.count(&chat);
        assert_eq!(find.matches, [0]);
    }
}
