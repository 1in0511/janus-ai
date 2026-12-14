use super::InlineStyle;
use crate::ui::atoms::TooltipExt;
use eframe::egui::{self, text::LayoutJob};

pub(in crate::ui::content::prose) fn follow(ui: &egui::Ui, url: &str, style: InlineStyle<'_>) {
    if let Some(target) = url.strip_prefix('#') {
        if let Some(document) = style.document {
            document.follow(ui, target);
        }
    } else if crate::ui::content::file_links::open(ui.ctx(), url) {
        // The app opens the file.
    } else if opens_externally(url) {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
}

/// Model output chooses link targets, so only web and mail addresses go to the system.
/// `file:`, `javascript:` and custom app schemes stay inert; the tooltip still shows them.
fn opens_externally(url: &str) -> bool {
    url.split_once(':').is_some_and(|(scheme, _)| {
        ["http", "https", "mailto"]
            .iter()
            .any(|allowed| scheme.eq_ignore_ascii_case(allowed))
    })
}

pub(super) fn paint(
    ui: &mut egui::Ui,
    mut job: LayoutJob,
    links: Vec<(usize, String)>,
    formulas: Vec<super::super::math::InlineFormula>,
    style: InlineStyle<'_>,
    key: Option<egui::Id>,
) {
    if job.text.is_empty() {
        return;
    }
    job.wrap.max_width =
        (ui.available_width() - if style.stream.is_some() { 5. } else { 0. }).max(1.);
    job.halign = style.align.unwrap_or(egui::Align::Min);
    let galley = super::super::text_layout::layout(ui, job);
    let marks = crate::ui::content::find::reserve(ui);
    let response = if let Some(stream) = style.stream {
        stream.label(ui, key.unwrap_or_else(|| ui.next_auto_id()), galley.clone())
    } else {
        ui.add(egui::Label::new(galley.clone()).selectable(true))
    };
    let origin = match galley.job.halign {
        egui::Align::Min => response.rect.left_top(),
        egui::Align::Center => response.rect.center_top(),
        egui::Align::Max => response.rect.right_top(),
    };
    crate::ui::content::find::mark(ui, marks, &galley, origin);
    super::super::math::paint(ui, &formulas, &galley, origin, response.id);
    if let Some(stream) = style.stream
        && let Some(row) = galley.rows.last()
    {
        let tail = row
            .glyphs
            .last()
            .map(|glyph| glyph.logical_rect())
            .unwrap_or(row.rect);
        stream.tail(tail.translate(origin.to_vec2()));
    }
    for (section, url) in links {
        for (index, row) in galley.rows.iter().enumerate() {
            let rect = row
                .glyphs
                .iter()
                .filter(|glyph| glyph.section_index as usize == section)
                .map(|glyph| glyph.logical_rect())
                .reduce(|a, b| a.union(b));
            if let Some(rect) = rect {
                let rect = rect.translate(origin.to_vec2());
                if let (Some(document), Some(name)) = (style.document, url.strip_prefix("#fn-")) {
                    document.reference(ui, name, rect);
                }
                let link = ui
                    .interact(
                        rect,
                        response.id.with(("link", section, index)),
                        egui::Sense::click(),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .tooltip(crate::ui::content::file_links::shown(&url));
                // A screen reader names the link by its words, as egui's own links are.
                link.widget_info(|| {
                    let words = galley
                        .job
                        .sections
                        .get(section)
                        .and_then(|part| galley.job.text.get(part.byte_range.clone()))
                        .filter(|words| !words.trim().is_empty())
                        .unwrap_or(&url);
                    egui::WidgetInfo::labeled(egui::WidgetType::Link, ui.is_enabled(), words)
                });
                if link.clicked() {
                    follow(ui, &url, style);
                }
            }
        }
    }
}
