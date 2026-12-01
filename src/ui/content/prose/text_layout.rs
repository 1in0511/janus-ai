use eframe::egui::{self, Galley, text::LayoutJob};
use std::sync::Arc;

fn is_variation_selector(character: char) -> bool {
    matches!(character, '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}')
}

pub(super) fn layout(ui: &egui::Ui, job: LayoutJob) -> Arc<Galley> {
    if !job.text.chars().any(is_variation_selector) {
        return ui.fonts(|fonts| fonts.layout_job(job));
    }

    // egui 0.31 treats variation selectors as standalone missing glyphs. Lay them
    // out using a supported zero-width control, then restore the original text
    // and character identities so selection, copy, links and streaming stay exact.
    let mut display = job.clone();
    display.text.clear();
    for section in &mut display.sections {
        let text = &job.text[section.byte_range.clone()];
        section.byte_range.start = display.text.len();
        display.text.extend(text.chars().map(|character| {
            if is_variation_selector(character) {
                '\u{2060}'
            } else {
                character
            }
        }));
        section.byte_range.end = display.text.len();
    }

    let mut galley = (*ui.fonts(|fonts| fonts.layout_job(display))).clone();
    let mut characters = job.text.chars();
    for row in &mut galley.rows {
        for glyph in &mut row.glyphs {
            if let Some(character) = characters.next() {
                glyph.chr = character;
            }
        }
        if row.ends_with_newline {
            characters.next();
        }
    }
    galley.job = Arc::new(job);
    Arc::new(galley)
}
