//! Marks the text that the conversation's find bar looks for, wherever messages draw
//! text: prose, code and the user's own bubbles.
use eframe::egui::{self, Galley, Pos2, Rect, Shape, layers::ShapeIdx};
use std::{ops::Range, sync::Arc};

fn key() -> egui::Id {
    egui::Id::new("find-in-chat-needle")
}

/// Sets what text drawn from now on marks; `None` or blank marks nothing.
pub(crate) fn set(context: &egui::Context, needle: Option<&str>) {
    let needle = needle.map(str::trim).filter(|needle| !needle.is_empty());
    context.data_mut(|data| match needle {
        Some(needle) => {
            if data.get_temp::<Arc<str>>(key()).as_deref() != Some(needle) {
                data.insert_temp(key(), Arc::<str>::from(needle));
            }
        }
        None => data.remove::<Arc<str>>(key()),
    });
}

fn needle(context: &egui::Context) -> Option<Arc<str>> {
    context.data(|data| data.get_temp::<Arc<str>>(key()))
}

/// What the find bar looks for, when `text` holds it; `text` is made only while it
/// looks for something.
pub(crate) fn held_in(context: &egui::Context, text: impl FnOnce() -> String) -> Option<Arc<str>> {
    let needle = needle(context)?;
    let holds = occurrences(&text(), &needle).next().is_some();
    holds.then_some(needle)
}

/// Byte ranges where `needle` occurs in `haystack`, letter case aside, without overlaps.
pub(crate) fn occurrences<'a>(
    haystack: &'a str,
    needle: &'a str,
) -> impl Iterator<Item = Range<usize>> + 'a {
    let mut start = 0;
    std::iter::from_fn(move || {
        let found = crate::domain::find_ignoring_case(haystack, needle, start)?;
        start = found.end;
        Some(found)
    })
}

/// Character ranges of the occurrences, as galley glyphs count them.
fn character_ranges(text: &str, needle: &str) -> Vec<Range<usize>> {
    let mut found = occurrences(text, needle).peekable();
    let mut ranges = Vec::new();
    let mut open: Option<(usize, usize)> = None;
    let ends = text.char_indices().map(|(byte, _)| byte);
    for (character, byte) in ends.chain([text.len()]).enumerate() {
        if let Some((start, end)) = open
            && byte == end
        {
            ranges.push(start..character);
            open = None;
        }
        if open.is_none() && found.peek().is_some_and(|range| range.start == byte) {
            open = found.next().map(|range| (character, range.end));
        }
    }
    ranges
}

/// Keeps a place under text about to be drawn, when there is anything to mark.
pub(crate) fn reserve(ui: &egui::Ui) -> Option<ShapeIdx> {
    needle(ui.ctx()).map(|_| ui.painter().add(Shape::Noop))
}

/// Marks the occurrences in `galley`, drawn with its top left at `origin`, in the place
/// `reserve` kept.
pub(crate) fn mark(ui: &egui::Ui, place: Option<ShapeIdx>, galley: &Galley, origin: Pos2) {
    let (Some(place), Some(needle)) = (place, needle(ui.ctx())) else {
        return;
    };
    let ranges = character_ranges(galley.text(), &needle);
    if ranges.is_empty() {
        return;
    }
    let mut ranges = ranges.into_iter().peekable();
    let mut rects = Vec::new();
    let mut character = 0;
    for row in &galley.rows {
        let mut current: Option<Rect> = None;
        for glyph in &row.glyphs {
            while ranges.peek().is_some_and(|range| range.end <= character) {
                ranges.next();
            }
            if ranges
                .peek()
                .is_some_and(|range| range.contains(&character))
            {
                // The font's own height, not the row's, which line spacing stretches.
                let rect = Rect::from_min_size(
                    glyph.pos - egui::vec2(0., glyph.font_ascent),
                    egui::vec2(glyph.advance_width, glyph.font_height),
                );
                current = Some(current.map_or(rect, |current| current.union(rect)));
            } else if let Some(rect) = current.take() {
                rects.push(rect);
            }
            character += 1;
        }
        rects.extend(current);
        if row.ends_with_newline {
            character += 1;
        }
    }
    let color = crate::ui::theme::palette(ui.ctx()).find_match();
    ui.painter().set(
        place,
        Shape::Vec(
            rects
                .into_iter()
                .map(|rect| {
                    Shape::rect_filled(
                        rect.translate(origin.to_vec2()).expand2(egui::vec2(1., 1.)),
                        3.,
                        color,
                    )
                })
                .collect(),
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn occurrences_ignore_letter_case_and_count_characters_not_bytes() {
        let found: Vec<_> = occurrences("Rust rust RUST", "rust").collect();
        assert_eq!(found, [0..4, 5..9, 10..14]);
        assert_eq!(occurrences("aaaa", "aa").count(), 2);
        assert_eq!(occurrences("abc", "").count(), 0);
        assert_eq!(character_ranges("时长 1h30m 时长", "时长"), [0..2, 9..11]);
        assert_eq!(character_ranges("abab", "ab"), [0..2, 2..4]);
        assert_eq!(character_ranges("Привет, привет", "ПРИВЕТ"), [0..6, 8..14]);
    }
}
