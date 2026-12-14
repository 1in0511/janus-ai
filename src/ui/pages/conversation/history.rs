use crate::domain::{Chat, execution::Trace};
use eframe::egui;
use std::hash::{Hash, Hasher};

const PAGE: usize = 40;

// Keep the newest turns cheap on the first visit, without discarding old context.
// This state belongs to each conversation and survives switching to another one.
pub(super) fn start(ui: &mut egui::Ui, chat: &Chat) -> usize {
    let key = egui::Id::new(("history-start", chat.id));
    let mut start = ui
        .ctx()
        .data(|data| data.get_temp::<usize>(key))
        .unwrap_or_else(|| chat.messages.len().saturating_sub(PAGE));
    start = start.min(chat.messages.len().saturating_sub(1));
    // Never strand a regenerated, shorter conversation behind the old boundary.
    if chat.messages.len() <= PAGE {
        start = 0;
    }
    if start > 0 {
        let response = ui.small_button(tf!(
            "加载较早的消息（还有 {start} 条）",
            "Load earlier messages ({start} more)"
        ));
        if response.clicked() {
            start = start.saturating_sub(PAGE);
            ui.ctx().request_repaint();
        }
        ui.add_space(12.);
    }
    ui.ctx().data_mut(|data| data.insert_temp(key, start));
    start
}

/// Makes sure the page of history shown reaches back to `position`.
pub(super) fn reveal(ui: &egui::Ui, chat: &Chat, position: usize) {
    let key = egui::Id::new(("history-start", chat.id));
    ui.ctx().data_mut(|data| {
        let start = data
            .get_temp::<usize>(key)
            .unwrap_or_else(|| chat.messages.len().saturating_sub(PAGE));
        if start > position {
            data.insert_temp(key, position);
        }
    });
}

/// What tells a message's text apart from what it was when its height was measured:
/// its length, beginning and end. Every row of the page is checked every frame, and
/// reading whole texts made a long chat shown from far back slow on each frame; a row
/// on screen is laid out again whatever this says, so a change it misses only leaves an
/// off-screen row's space a little off until it is shown.
pub(super) fn sample(text: &str, hash: &mut impl Hasher) {
    let bytes = text.as_bytes();
    bytes.len().hash(hash);
    bytes[..bytes.len().min(64)].hash(hash);
    bytes[bytes.len().saturating_sub(64)..].hash(hash);
}

#[derive(Clone, Copy)]
struct Height {
    signature: u64,
    width: f32,
    height: f32,
}

/// A part of the page that keeps the room it was last drawn in while it is out of view,
/// instead of being laid out again on every frame.
pub(super) struct Measured {
    key: egui::Id,
    signature: u64,
    width: f32,
    top: f32,
}

impl Measured {
    /// `signature` tells what the part shows apart from what it showed when measured.
    pub(super) fn new(ui: &egui::Ui, key: egui::Id, mut hash: impl Hasher) -> Self {
        let preferences = crate::ui::theme::preferences(ui.ctx());
        preferences.font_size.to_bits().hash(&mut hash);
        preferences.code_font_size.to_bits().hash(&mut hash);
        preferences.line_spacing.to_bits().hash(&mut hash);
        preferences.thinking.hash(&mut hash);
        preferences.tool_details_expanded.hash(&mut hash);
        // Text is laid out in pixels, so it wraps differently once zoomed even where the
        // column keeps its width in points.
        ui.ctx().pixels_per_point().to_bits().hash(&mut hash);
        Self {
            key,
            signature: hash.finish(),
            width: ui.available_width(),
            top: ui.cursor().min.y,
        }
    }

    /// Takes the part's measured room, when it is out of view and unchanged since.
    pub(super) fn skip(&self, ui: &mut egui::Ui) -> bool {
        let cached = ui.ctx().data(|data| data.get_temp::<Height>(self.key));
        if let Some(height) =
            cached.filter(|h| h.signature == self.signature && (h.width - self.width).abs() < 0.5)
        {
            let viewport = ui.clip_rect().expand(300.);
            if self.top + height.height < viewport.top() || self.top > viewport.bottom() {
                // Match a rendered child UI, including its trailing item spacing,
                // so culling never changes the scrollbar's content extent.
                ui.allocate_space(egui::vec2(
                    self.width,
                    (height.height - ui.spacing().item_spacing.y).max(0.),
                ));
                return true;
            }
        }
        false
    }

    /// Notes the room the part took, once drawn.
    pub(super) fn record(self, ui: &egui::Ui) {
        ui.ctx().data_mut(|data| {
            data.insert_temp(
                self.key,
                Height {
                    signature: self.signature,
                    width: self.width,
                    height: ui.cursor().min.y - self.top,
                },
            )
        });
    }
}

/// A message of the page.
pub(super) struct Row(Measured);

impl Row {
    pub(super) fn new(ui: &egui::Ui, chat: &Chat, position: usize, traces: &[&Trace]) -> Self {
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        let message = &chat.messages[position];
        (position + 1 == chat.messages.len()).hash(&mut hash);
        sample(&message.content, &mut hash);
        message.attachments.hash(&mut hash);
        sample(
            message.reasoning_content.as_deref().unwrap_or_default(),
            &mut hash,
        );
        for trace in traces {
            trace.request.hash(&mut hash);
            steps(&trace.steps, &mut hash);
        }
        Self(Measured::new(
            ui,
            egui::Id::new(("message-height", chat.id, position)),
            hash,
        ))
    }

    pub(super) fn skip(&self, ui: &mut egui::Ui, dynamic: bool) -> bool {
        !dynamic && self.0.skip(ui)
    }

    pub(super) fn record(self, ui: &egui::Ui) {
        self.0.record(ui);
    }
}

/// What tells steps apart from what they were when measured.
pub(super) fn steps(steps: &[crate::domain::execution::Step], hash: &mut impl Hasher) {
    steps.len().hash(hash);
    for step in steps {
        step.text_offset.hash(hash);
        step.finished_at.hash(hash);
        step.detail.len().hash(hash);
        step.output.len().hash(hash);
        step.thinking.len().hash(hash);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(
        context: &egui::Context,
        chat: &Chat,
        events: Vec<egui::Event>,
    ) -> (usize, egui::FullOutput) {
        let mut start_index = 0;
        let output = context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(500., 300.),
                )),
                events,
                ..Default::default()
            },
            |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    start_index = start(ui, chat);
                });
            },
        );
        (start_index, output)
    }

    #[test]
    fn history_pages_preserve_context_and_expand_per_conversation() {
        let context = egui::Context::default();
        let mut chat = Chat::new(1);
        for _ in 0..50 {
            chat.begin("question".into());
        }
        let (index, output) = page(&context, &chat, vec![]);
        assert_eq!(index, 60);
        let position = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text.contains("加载较早") => {
                    Some(text.pos + text.galley.size() / 2.)
                }
                _ => None,
            })
            .unwrap();
        let events = vec![
            egui::Event::PointerMoved(position),
            egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ];
        assert_eq!(page(&context, &chat, events).0, 20);
        assert_eq!(chat.messages.len(), 100);
        page(&context, &Chat::new(2), vec![]);
        assert_eq!(page(&context, &chat, vec![]).0, 20);
        chat.restart_from(0, "edited").unwrap();
        assert_eq!(page(&context, &chat, vec![]).0, 0);
    }

    fn rows(context: &egui::Context, chat: &Chat, width: f32) -> (f32, Vec<usize>) {
        let mut result = (0., Vec::new());
        let _ = context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 300.),
                )),
                ..Default::default()
            },
            |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    let output = crate::ui::layout::scroll::show(
                        ui,
                        "height-test",
                        egui::ScrollArea::vertical(),
                        |ui| {
                            for (position, message) in chat.messages.iter().enumerate() {
                                let row = Row::new(ui, chat, position, &[]);
                                if row.skip(ui, false) {
                                    continue;
                                }
                                result.1.push(position);
                                ui.push_id(position, |ui| {
                                    ui.label(&message.content);
                                    ui.add_space(24.);
                                });
                                row.record(ui);
                            }
                        },
                    );
                    result.0 = output.content_size.y;
                });
            },
        );
        result
    }

    #[test]
    fn skipped_rows_keep_scroll_extent_and_invalidate_for_content_and_width() {
        let context = egui::Context::default();
        let mut chat = Chat::new(1);
        for _ in 0..50 {
            chat.begin("A line of text".into());
        }
        let first = rows(&context, &chat, 500.);
        let cached = rows(&context, &chat, 500.);
        assert_eq!(first.1.len(), 100);
        assert!(cached.1.len() < 30);
        assert!(
            (first.0 - cached.0).abs() < 1.,
            "first={}, cached={}, visible={:?}",
            first.0,
            cached.0,
            cached.1
        );
        chat.messages[70].content = "changed\n".repeat(10);
        let changed = rows(&context, &chat, 500.);
        assert!(changed.1.contains(&70));
        assert!(changed.0 > cached.0);
        let resized = rows(&context, &chat, 420.);
        assert_eq!(resized.1.len(), 100);
        crate::ui::theme::apply_preferences(
            &context,
            crate::domain::settings::Preferences {
                font_size: 20.,
                ..Default::default()
            },
        );
        assert_eq!(rows(&context, &chat, 420.).1.len(), 100);
    }
}
