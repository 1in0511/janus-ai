mod anchors;
mod autolink;
mod blocks;
mod cache;
mod details;
mod inline;
mod list;
mod math;
mod media;
mod table;
mod text_layout;
mod tree;

use super::preview::PreviewRequest;
use anchors::Document;
use eframe::egui;
use inline::{InlineStyle, inline};
use pulldown_cmark::{CodeBlockKind, Event, Tag};
use tree::Node;

#[cfg(test)]
pub fn show(ui: &mut egui::Ui, source: &str) {
    show_streamed(ui, source, None, &mut None);
}

/// An inline formula as the reply wrote it: `\( … \)` is read as `${ … }$`, and the
/// braces that keep it in one piece are not the reply's. TeX reads `{x}` as `x`.
pub(in crate::ui::content) fn written_formula(text: &str) -> &str {
    let Some(inner) = text
        .strip_prefix('{')
        .and_then(|text| text.strip_suffix('}'))
    else {
        return text;
    };
    let mut depth = 0usize;
    let mut escaped = false;
    for c in inner.chars() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '{' => depth += 1,
            '}' if depth == 0 => return text,
            '}' => depth -= 1,
            _ => {}
        }
    }
    if depth == 0 && !escaped {
        inner.trim()
    } else {
        text
    }
}

/// The Markdown events `source` is drawn from, in order, each folded section as its
/// title and then its body: what a reply copied as HTML is written from, so it reads as
/// shown, with Chinese emphasis, prices, `\[…\]` formulas and sections written without
/// blank lines read as they are here.
pub(super) fn shown_events(source: &str) -> Vec<Event<'static>> {
    fn walk(nodes: Vec<Node<'static>>, out: &mut Vec<Event<'static>>, in_html: bool) {
        for node in nodes {
            if let Some(details) = node.details {
                // A section right after a line of HTML is read inside its block, whose
                // text is copied as plain lines: the block is closed around it.
                if in_html {
                    out.push(Event::End(pulldown_cmark::TagEnd::HtmlBlock));
                }
                walk(details.summary, out, false);
                walk(node.children, out, false);
                if in_html {
                    out.push(Event::Start(Tag::HtmlBlock));
                }
                continue;
            }
            match node.event {
                Event::Start(tag) => {
                    let end = tag.to_end();
                    let html = matches!(tag, Tag::HtmlBlock);
                    out.push(Event::Start(tag));
                    walk(node.children, out, html);
                    out.push(Event::End(end));
                }
                event => out.push(event),
            }
        }
    }
    let mut out = Vec::new();
    walk(parsed(source), &mut out, false);
    out
}

/// `source` as the text it shows, one line per block.
pub(super) fn shown_text(source: &str) -> String {
    fn walk(nodes: &[Node<'_>], out: &mut String) {
        for node in nodes {
            if let Some(details) = &node.details {
                walk(&details.summary, out);
                out.push('\n');
            }
            match &node.event {
                Event::Text(value)
                | Event::Code(value)
                | Event::InlineMath(value)
                | Event::DisplayMath(value) => out.push_str(value),
                Event::Html(value) | Event::InlineHtml(value) => {
                    out.push_str(&super::markdown::html(value));
                }
                // As the reply shows it, a single line break included.
                Event::SoftBreak | Event::HardBreak => out.push('\n'),
                Event::Start(
                    Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. },
                ) => walk(&node.children, out),
                Event::Start(_) => {
                    walk(&node.children, out);
                    out.push('\n');
                }
                _ => {}
            }
        }
    }
    let mut out = String::new();
    walk(&parsed(source), &mut out);
    out
}

/// `source` as a tree of blocks. Should the Markdown parser trip over it, as
/// pulldown-cmark has on odd nesting, the reply shows as its plain text instead of
/// closing the window, and a chat that holds it can still be opened; the crash report is
/// saved all the same.
fn parsed(source: &str) -> Vec<Node<'static>> {
    crate::crash::guarded(
        || details::parse(source, 0, 0),
        || {
            let text = Node {
                event: Event::Text(source.to_owned().into()),
                offset: 0,
                children: Vec::new(),
                details: None,
            };
            vec![Node {
                event: Event::Start(Tag::Paragraph),
                offset: 0,
                children: vec![text],
                details: None,
            }]
        },
    )
}

pub(super) fn show_streamed(
    ui: &mut egui::Ui,
    source: &str,
    stream: Option<super::streaming::Stream<'_>>,
    preview: &mut Option<PreviewRequest>,
) {
    let closed;
    let source = match stream {
        Some(stream) if stream.animate => {
            closed = closing_marks(without_underline(source));
            closed.as_ref()
        }
        _ => source,
    };
    let nodes = cache::nodes(ui.ctx(), source);
    let document = Document::new(ui.id().with("markdown-document"), &nodes);
    ui.scope(|ui| {
        ui.visuals_mut().code_bg_color = egui::Color32::TRANSPARENT;
        Renderer {
            preview,
            footnotes_started: false,
        }
        .sequence(
            ui,
            &nodes,
            InlineStyle {
                stream,
                document: Some(&document),
                ..Default::default()
            },
        );
    });
}

/// `source` without a last line of only `-` or `=`, as a reply streaming in has before
/// the rest of a list item or rule arrives: Markdown would read it as underlining the
/// line above, which would show as a heading until the next word came.
fn without_underline(source: &str) -> &str {
    let start = source.rfind('\n').map_or(0, |at| at + 1);
    let line = &source[start..];
    let indent = line.len() - line.trim_start_matches(' ').len();
    let marks = line.trim();
    let underline = indent <= 3
        && !marks.is_empty()
        && (marks.bytes().all(|b| b == b'-') || marks.bytes().all(|b| b == b'='));
    if start > 0 && underline {
        &source[..start]
    } else {
        source
    }
}

/// `source` with the bold or inline code its last paragraph opened and has not closed
/// yet closed at its end, as a reply streaming in has before the closing marks arrive:
/// the text shows as it will, rather than with the marks as typed. Only added at the
/// end, so the offsets that name what is shown stay as they are.
fn closing_marks(source: &str) -> std::borrow::Cow<'_, str> {
    let fences = source
        .lines()
        .filter(|line| {
            let line = line.trim_start_matches(' ');
            line.starts_with("```") || line.starts_with("~~~")
        })
        .count();
    let paragraph = &source[source.rfind("\n\n").map_or(0, |at| at + 2)..];
    if fences % 2 == 1 || paragraph.ends_with(char::is_whitespace) {
        return source.into();
    }
    // Inline code first: what it holds is not Markdown.
    let mut outside = String::new();
    let mut code = false;
    let mut ticks = 0;
    let mut chars = paragraph.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if c != '`' {
            if !code {
                outside.push(c);
            }
            continue;
        }
        let run = paragraph[at..].len() - paragraph[at..].trim_start_matches('`').len();
        for _ in 1..run {
            chars.next();
        }
        // Only single backticks: a longer run is closed only by one as long.
        if run == 1 {
            ticks += 1;
            code = !code;
        }
    }
    let mut closers = String::new();
    if ticks % 2 == 1 && !paragraph.ends_with('`') {
        closers.push('`');
    }
    let opened = outside.matches("**").count() % 2 == 1;
    let after = outside.rsplit_once("**").map_or("", |(_, after)| after);
    if opened && after.starts_with(|c: char| !c.is_whitespace() && c != '*') {
        closers.push_str("**");
    }
    if closers.is_empty() {
        source.into()
    } else {
        format!("{source}{closers}").into()
    }
}

struct Renderer<'a> {
    preview: &'a mut Option<PreviewRequest>,
    footnotes_started: bool,
}

fn is_inline(node: &Node<'_>) -> bool {
    node.details.is_none()
        && matches!(
            &node.event,
            Event::Start(
                Tag::Emphasis
                    | Tag::Strong
                    | Tag::Strikethrough
                    | Tag::Link { .. }
                    | Tag::Image { .. }
            ) | Event::Text(_)
                | Event::Code(_)
                | Event::Html(_)
                | Event::InlineHtml(_)
                | Event::SoftBreak
                | Event::HardBreak
                | Event::FootnoteReference(_)
                | Event::TaskListMarker(_)
                | Event::InlineMath(_)
        )
}

impl Renderer<'_> {
    fn sequence(&mut self, ui: &mut egui::Ui, nodes: &[Node<'_>], style: InlineStyle<'_>) {
        let mut spans = Vec::new();
        for node in nodes {
            if is_inline(node) {
                spans.push(node);
                continue;
            }
            inline(ui, &spans, style);
            spans.clear();
            // Not even the space between blocks for an HTML block with nothing to show.
            if node.details.is_none()
                && matches!(node.event, Event::Start(Tag::HtmlBlock))
                && inline::html_text(&node.children).is_none()
            {
                continue;
            }
            ui.push_id(node.offset, |ui| self.block(ui, node, style));
        }
        inline(ui, &spans, style);
    }

    fn block(&mut self, ui: &mut egui::Ui, node: &Node<'_>, style: InlineStyle<'_>) {
        if let Some(details) = &node.details {
            details::show(ui, self, node, details, style);
            return;
        }
        match &node.event {
            Event::Start(Tag::Paragraph) => self.sequence(ui, &node.children, style),
            Event::DisplayMath(source) => math::display(ui, source, style),
            Event::Start(Tag::Heading { id, .. }) => self.heading(ui, node, id.as_deref(), style),
            Event::Start(Tag::List(start)) => list::show(ui, self, node, *start, style),
            Event::Start(Tag::BlockQuote(kind)) => self.quote(ui, node, *kind, style),
            Event::Start(Tag::Table(alignments)) => table::show(ui, node, alignments, style),
            Event::Start(Tag::CodeBlock(kind)) => {
                let language = match kind {
                    CodeBlockKind::Fenced(info) => info.split_whitespace().next().unwrap_or("text"),
                    CodeBlockKind::Indented => "text",
                };
                let source = tree::text(&node.children);
                let response = ui.scope(|ui| {
                    // Only while text is still arriving: a reply shown from history, or
                    // one that has settled, is highlighted whole.
                    if style.stream.is_some_and(|stream| stream.animate) {
                        super::code_block::streaming_code(ui, &source, language, self.preview)
                    } else {
                        super::code(ui, &source, language, None, self.preview)
                    }
                });
                if let Some(stream) = style.stream {
                    stream.block_tail(response.response.rect);
                }
            }
            Event::Start(Tag::FootnoteDefinition(label)) => self.footnote(ui, node, label, style),
            Event::Start(Tag::MetadataBlock(_)) => {}
            Event::Start(Tag::HtmlBlock) => inline::html_block(ui, &node.children, style),
            Event::Rule => self.rule(ui, style),
            _ => self.sequence(ui, &node.children, style),
        }
    }
}

#[cfg(test)]
mod tests;
