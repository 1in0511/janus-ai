//! Parts of a long page that are not laid out while they are out of view.
use eframe::egui;
use std::hash::{Hash, Hasher};

/// What tells a message's text apart from what it was when its height was measured:
/// its length, beginning and end. Every row of the page is checked every frame, and
/// reading whole texts made a long chat shown from far back slow on each frame; a row
/// on screen is laid out again whatever this says, so a change it misses only leaves an
/// off-screen row's space a little off until it is shown.
pub(crate) fn sample(text: &str, hash: &mut impl Hasher) {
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
pub(crate) struct Measured {
    key: egui::Id,
    signature: u64,
    width: f32,
    top: f32,
}

impl Measured {
    /// `signature` tells what the part shows apart from what it showed when measured.
    pub(crate) fn new(ui: &egui::Ui, key: egui::Id, mut hash: impl Hasher) -> Self {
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
    pub(crate) fn skip(&self, ui: &mut egui::Ui) -> bool {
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
    pub(crate) fn record(self, ui: &egui::Ui) {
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
