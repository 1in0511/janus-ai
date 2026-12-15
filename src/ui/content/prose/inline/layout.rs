use super::{InlineStyle, Node, font_size, line_height};
use eframe::egui::{self, RichText, text::LayoutJob};
use pulldown_cmark::{Event, Tag};

pub(super) fn append(
    ui: &egui::Ui,
    nodes: &[&Node<'_>],
    style: InlineStyle<'_>,
    job: &mut LayoutJob,
    links: &mut Vec<(usize, String)>,
    formulas: &mut Vec<super::super::math::InlineFormula>,
) {
    // Text between `<sup>` and `</sup>`, or `<sub>` and `</sub>`, as in `mc<sup>2</sup>`
    // or `H<sub>2</sub>O`: smaller, and raised or lowered.
    let mut raised = None;
    for node in nodes {
        if let Event::InlineHtml(tag) = &node.event
            && let Some(change) = script(tag)
        {
            raised = change;
            continue;
        }
        let first = job.sections.len();
        append_node(ui, node, style, job, links, formulas);
        if let Some(align) = raised
            && !matches!(node.event, Event::InlineMath(_))
        {
            for section in &mut job.sections[first..] {
                section.format.font_id.size *= 0.72;
                section.format.valign = align;
            }
        }
    }
}

/// What a `<sup>` or `<sub>` tag, opening or closing, does to the text after it.
fn script(tag: &str) -> Option<Option<egui::Align>> {
    let name = tag
        .strip_prefix('<')?
        .strip_suffix('>')?
        .trim()
        .to_ascii_lowercase();
    match name.as_str() {
        "sup" => Some(Some(egui::Align::TOP)),
        "sub" => Some(Some(egui::Align::BOTTOM)),
        "/sup" | "/sub" => Some(None),
        _ => None,
    }
}

fn append_node(
    ui: &egui::Ui,
    node: &Node<'_>,
    style: InlineStyle<'_>,
    job: &mut LayoutJob,
    links: &mut Vec<(usize, String)>,
    formulas: &mut Vec<super::super::math::InlineFormula>,
) {
    let text = match &node.event {
        Event::Text(text) => text.to_string(),
        Event::Html(text) | Event::InlineHtml(text) => crate::ui::content::markdown::html(text),
        // A `$$` formula where only a line of text fits, in a table cell or a heading,
        // is drawn in the line.
        Event::InlineMath(text) | Event::DisplayMath(text) => {
            let section = job.sections.len();
            if super::super::math::append(ui, text, style, job, formulas) {
                if let Some(link) = style.link {
                    links.push((section, link.into()));
                }
            } else {
                append_text(
                    ui,
                    crate::ui::content::prose::written_formula(text),
                    InlineStyle {
                        code: true,
                        ..style
                    },
                    job,
                    links,
                );
            }
            return;
        }
        Event::Code(text) => {
            // A file in the chat's folder, as in `src/main.rs:42`, opens from here.
            let file = style
                .link
                .is_none()
                .then(|| crate::ui::content::file_links::link(ui.ctx(), text))
                .flatten();
            append_text(
                ui,
                text,
                InlineStyle {
                    code: true,
                    link: file.as_deref().or(style.link),
                    ..style
                },
                job,
                links,
            );
            return;
        }
        // A single line break in a reply is meant, as in a poem or an address; read as a
        // space it would also put a gap between two lines of Chinese.
        Event::SoftBreak | Event::HardBreak => "\n".into(),
        Event::FootnoteReference(name) => {
            let number = style
                .document
                .map(|doc| doc.number(name))
                .unwrap_or_else(|| name.to_string());
            let target = format!("#fn-{name}");
            append_text(
                ui,
                &format!("[{number}]"),
                InlineStyle {
                    link: Some(&target),
                    ..style
                },
                job,
                links,
            );
            return;
        }
        Event::TaskListMarker(_) => return,
        Event::Start(tag) => {
            let style = tagged(tag, style);
            append(
                ui,
                &node.children.iter().collect::<Vec<_>>(),
                style,
                job,
                links,
                formulas,
            );
            return;
        }
        _ => return,
    };
    append_text(ui, &text, style, job, links);
}

pub(super) fn tagged<'a>(tag: &'a Tag<'_>, style: InlineStyle<'a>) -> InlineStyle<'a> {
    match tag {
        Tag::Strong => InlineStyle {
            strong: true,
            ..style
        },
        Tag::Emphasis => InlineStyle {
            emphasis: true,
            ..style
        },
        Tag::Strikethrough => InlineStyle {
            strike: true,
            ..style
        },
        Tag::Link { dest_url, .. } => InlineStyle {
            link: (!crate::ui::content::file_links::is_file_link(dest_url)).then_some(dest_url),
            ..style
        },
        _ => style,
    }
}

pub(super) fn append_text(
    ui: &egui::Ui,
    text: &str,
    style: InlineStyle<'_>,
    job: &mut LayoutJob,
    links: &mut Vec<(usize, String)>,
) {
    if style.link.is_some() {
        append_styled_text(ui, text, style, job, links);
        return;
    }
    let mut start = 0;
    for range in super::super::autolink::ranges(text) {
        if range.start > start {
            append_styled_text(ui, &text[start..range.start], style, job, links);
        }
        let url = &text[range.clone()];
        append_styled_text(
            ui,
            url,
            InlineStyle {
                link: Some(url),
                ..style
            },
            job,
            links,
        );
        start = range.end;
    }
    if start < text.len() {
        append_styled_text(ui, &text[start..], style, job, links);
    }
}

fn append_styled_text(
    ui: &egui::Ui,
    text: &str,
    style: InlineStyle<'_>,
    job: &mut LayoutJob,
    links: &mut Vec<(usize, String)>,
) {
    let font_size = font_size(ui);
    let mut rich = RichText::new(text)
        .size(font_size)
        .line_height(Some(line_height(ui)));
    if style.strong {
        rich = rich.strong();
    }
    if style.emphasis {
        rich = rich.italics();
    }
    if style.strike {
        rich = rich.strikethrough();
    }
    if style.weak {
        rich = rich.weak();
    }
    let colors = crate::ui::theme::palette(ui.ctx());
    if colors.customized {
        rich = rich.color(if style.weak {
            colors.muted
        } else {
            ui.visuals().text_color()
        });
    }
    if style.code {
        rich = rich.monospace();
    }
    if style.link.is_some() {
        rich = rich.color(ui.visuals().hyperlink_color).underline();
    }
    let first = job.sections.len();
    rich.append_to(
        job,
        ui.style(),
        egui::FontSelection::Default,
        egui::Align::Center,
    );
    if style.strong {
        let family = egui::FontFamily::Name(crate::ui::theme::STRONG_FONT_FAMILY.into());
        let available = ui.fonts(|fonts| fonts.families().contains(&family));
        for section in &mut job.sections[first..] {
            section.format.background = egui::Color32::TRANSPARENT;
            if available {
                section.format.font_id.family = family.clone();
            }
        }
    }
    if let Some(url) = style.link {
        links.extend((first..job.sections.len()).map(|section| (section, url.into())));
    }
}
