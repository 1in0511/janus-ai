use super::{Formula, cache, source_menu};
use crate::ui::content::prose::inline::{InlineStyle, font_size, line_height};
use eframe::egui::{self, Color32, FontId, Rect, text::LayoutJob};
use std::sync::Arc;

pub(in crate::ui::content::prose) struct InlineFormula {
    section: usize,
    source: String,
    formula: Arc<Formula>,
    size: egui::Vec2,
    color: Color32,
}

pub(in crate::ui::content::prose) fn append(
    ui: &egui::Ui,
    source: &str,
    style: InlineStyle<'_>,
    job: &mut LayoutJob,
    formulas: &mut Vec<InlineFormula>,
) -> bool {
    let Ok(formula) = cache::get(ui.ctx(), source, false) else {
        return false;
    };
    let size = formula.size(font_size(ui), (ui.available_width() - 6.).max(1.));
    // Two non-breaking spaces, which egui never splits across lines, reserve the
    // formula's exact width: the space between them makes up the rest. They are in the
    // paragraph's own font, so no font of a new size is made for each formula, which
    // would put a large glyph in egui's font atlas each time. Their explicit line height
    // keeps fractions and radicals clear of adjacent lines. The SVG is painted in that
    // slot after normal paragraph wrapping.
    let font_id = FontId::proportional(font_size(ui));
    let advance = ui.fonts(|fonts| fonts.glyph_width(&font_id, '\u{a0}'));
    let section = job.sections.len();
    job.append(
        "\u{a0}\u{a0}",
        0.,
        egui::TextFormat {
            font_id,
            extra_letter_spacing: size.x - 2. * advance,
            line_height: Some((size.y + 4.).max(line_height(ui))),
            color: Color32::TRANSPARENT,
            valign: egui::Align::Center,
            ..Default::default()
        },
    );
    formulas.push(InlineFormula {
        section,
        source: source.into(),
        formula,
        size,
        color: if style.link.is_some() {
            ui.visuals().hyperlink_color
        } else if style.weak {
            ui.visuals().weak_text_color()
        } else {
            ui.visuals().text_color()
        },
    });
    true
}

pub(in crate::ui::content::prose) fn paint(
    ui: &mut egui::Ui,
    formulas: &[InlineFormula],
    galley: &egui::Galley,
    origin: egui::Pos2,
    id: egui::Id,
) {
    super::copy::note(
        ui.ctx(),
        galley.text(),
        formulas.iter().filter_map(|formula| {
            let section = galley.job.sections.get(formula.section)?;
            Some((section.byte_range.clone(), formula.source.as_str()))
        }),
    );
    for formula in formulas {
        for row in &galley.rows {
            if let Some(glyph) = row
                .glyphs
                .iter()
                .find(|glyph| glyph.section_index as usize == formula.section)
            {
                let rect = Rect::from_min_size(
                    origin + egui::vec2(glyph.pos.x, row.rect.center().y - formula.size.y / 2.),
                    formula.size,
                );
                formula.formula.paint(ui, rect, formula.color);
                source_menu(
                    ui,
                    rect,
                    &formula.source,
                    id.with(("inline-formula", formula.section)),
                );
            }
        }
    }
}
