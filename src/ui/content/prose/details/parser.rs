use super::Details;
use crate::ui::content::prose::tree::{self, Node};
use pulldown_cmark::{Event, Parser, Tag};
use regex::Regex;
use std::{ops::Range, sync::LazyLock};

static TAGS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)</?(details|summary)\b(?:[^<>"']|"[^"]*"|'[^']*')*>"#).unwrap()
});
static ATTRIBUTES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"([^\s=/>]+)(?:\s*=\s*(?:"[^"]*"|'[^']*'|[^\s>]+))?"#).unwrap());

struct TagRange {
    range: Range<usize>,
    summary: bool,
    closing: bool,
}
struct Panel {
    range: Range<usize>,
    body: Range<usize>,
    summary: Option<Range<usize>>,
    open: bool,
}

fn blank(bytes: &mut [u8]) {
    for byte in bytes {
        if !matches!(byte, b'\n' | b'\r') {
            *byte = b' ';
        }
    }
}

// Mask only these safe HTML controls before parsing Markdown. This also lets
// CommonMark recognize fences *inside* HTML panels, which it normally treats as
// raw HTML. Source byte offsets remain unchanged for streaming widget IDs.
fn tags(source: &str) -> Vec<TagRange> {
    let matches: Vec<_> = TAGS.captures_iter(source).collect();
    if matches.is_empty() {
        return Vec::new();
    }
    let mut masked = source.as_bytes().to_vec();
    for tag in &matches {
        for byte in &mut masked[tag.get(0).unwrap().range()] {
            if !matches!(byte, b'\n' | b'\r') {
                *byte = b'x';
            }
        }
    }
    let masked = String::from_utf8(masked).unwrap();
    let mut code = Vec::new();
    let mut code_start = None;
    for (event, range) in
        Parser::new_ext(&masked, crate::ui::content::markdown::options()).into_offset_iter()
    {
        match event {
            Event::Start(Tag::CodeBlock(_)) => code_start = Some(range.start),
            Event::End(pulldown_cmark::TagEnd::CodeBlock) => {
                if let Some(start) = code_start.take() {
                    code.push(start..range.end);
                }
            }
            Event::Code(_) | Event::InlineMath(_) | Event::DisplayMath(_) => code.push(range),
            _ => {}
        }
    }
    matches
        .into_iter()
        .filter_map(|tag| {
            let whole = tag.get(0).unwrap();
            (!code.iter().any(|range| range.contains(&whole.start()))).then(|| TagRange {
                range: whole.range(),
                summary: tag[1].eq_ignore_ascii_case("summary"),
                closing: whole.as_str().starts_with("</"),
            })
        })
        .collect()
}

fn panels(source: &str) -> Vec<Panel> {
    let tags = tags(source);
    let mut result = Vec::new();
    let mut index = 0;
    while index < tags.len() {
        let start = &tags[index];
        index += 1;
        if start.summary || start.closing {
            continue;
        }
        let mut depth = 1;
        let mut summary_start = None;
        let mut summary = None;
        let mut end = source.len();
        let mut body_end = source.len();
        while let Some(tag) = tags.get(index) {
            index += 1;
            if !tag.summary {
                if tag.closing {
                    depth -= 1;
                } else {
                    depth += 1;
                }
                if depth == 0 {
                    end = tag.range.end;
                    body_end = tag.range.start;
                    break;
                }
            } else if depth == 1 {
                if !tag.closing && summary_start.is_none() && summary.is_none() {
                    summary_start = Some(tag.range.end);
                } else if tag.closing {
                    if let Some(from) = summary_start.take() {
                        summary = Some((from..tag.range.start, tag.range.end));
                    }
                }
            }
        }
        // An unfinished streamed summary remains the title until its end tag arrives.
        if let Some(from) = summary_start {
            summary = Some((from..body_end, body_end));
        }
        let body_start = summary.as_ref().map_or(start.range.end, |(_, end)| *end);
        result.push(Panel {
            range: start.range.start..end,
            body: body_start..body_end,
            summary: summary.map(|(range, _)| range),
            open: ATTRIBUTES
                .captures_iter(&source[start.range.start + 8..start.range.end - 1])
                .any(|attr| attr[1].eq_ignore_ascii_case("open")),
        });
    }
    result
}

/// `source` with LaTeX's `\[ … \]` and `\( … \)`, which DeepSeek, Qwen and GPT write
/// formulas in, as `$$ … $$` and `$ … $`, outside code; every byte keeps its place, so
/// offsets stay as they were. Markdown would otherwise read the backslashes as escapes
/// and show the formula as bracketed text, with `\{` and `\\` in it changed.
/// `\[1\]`, an escaped citation mark, stays as it is.
pub(in crate::ui::content::prose) fn latex_delimiters(source: &str) -> String {
    if !source.contains("\\[") && !source.contains("\\(") {
        return source.to_owned();
    }
    let mut code = Vec::new();
    let mut code_start = None;
    for (event, range) in
        Parser::new_ext(source, crate::ui::content::markdown::options()).into_offset_iter()
    {
        match event {
            Event::Start(Tag::CodeBlock(_)) => code_start = Some(range.start),
            Event::End(pulldown_cmark::TagEnd::CodeBlock) => {
                if let Some(start) = code_start.take() {
                    code.push(start..range.end);
                }
            }
            Event::Code(_) | Event::InlineMath(_) | Event::DisplayMath(_) => code.push(range),
            _ => {}
        }
    }
    // A block still being written runs to the end.
    if let Some(start) = code_start {
        code.push(start..source.len());
    }
    let in_code = |at: usize| code.iter().any(|range| range.contains(&at));
    let mut out = source.as_bytes().to_vec();
    let mut at = 0;
    while let Some(found) = source[at..].find('\\') {
        let start = at + found;
        at = start + 1;
        let (display, close) = match source.as_bytes().get(start + 1) {
            Some(b'[') => (true, "\\]"),
            Some(b'(') => (false, "\\)"),
            // An escaped backslash is not an opening one.
            Some(b'\\') => {
                at = start + 2;
                continue;
            }
            _ => continue,
        };
        if in_code(start) {
            continue;
        }
        let Some(length) = source[start + 2..].find(close) else {
            continue;
        };
        let end = start + 2 + length;
        let inner = &source[start + 2..end];
        let latex = inner.contains(['\\', '^', '_', '=', '{', '\n']);
        // An inline formula looks like one, or is a symbol or two, as in `\(x\)`; words
        // between brackets, as in "group with \( and \)", are left as written.
        let formula = latex
            || inner.contains(|c: char| c.is_ascii_digit() || "+-*/<>|()[],.".contains(c))
            || inner.trim().chars().count() <= 2;
        // A blank line ends a paragraph, and with it any formula.
        if inner.trim().is_empty()
            || inner.contains("\n\n")
            || if display { !latex } else { !formula }
        {
            continue;
        }
        if display {
            out[start..start + 2].copy_from_slice(b"$$");
            out[end..end + 2].copy_from_slice(b"$$");
        } else {
            // A brace group keeps every byte in place and the `$` touching the formula,
            // whatever spaces it has inside, with no space added around it.
            out[start..start + 2].copy_from_slice(b"${");
            out[end..end + 2].copy_from_slice(b"}$");
        }
        at = end + 2;
    }
    String::from_utf8(out).unwrap_or_else(|_| source.to_owned())
}

pub(in crate::ui::content::prose) fn parse(
    source: &str,
    base: usize,
    depth: usize,
) -> Vec<Node<'static>> {
    // Bound recursive HTML nesting, just as the mathematical parser does.
    let panels = if depth < 32 {
        panels(source)
    } else {
        Vec::new()
    };
    let mut masked = source.as_bytes().to_vec();
    for panel in &panels {
        blank(&mut masked[panel.range.clone()]);
        masked[panel.range.start..panel.range.start + 8].copy_from_slice(b"<!--d-->");
        masked[panel.range.start + 8] = b'\n';
        masked[panel.range.end - 1] = b'\n';
    }
    let masked = latex_delimiters(&String::from_utf8(masked).unwrap());
    let events: Vec<_> = pulldown_cmark::TextMergeWithOffset::new(
        Parser::new_ext(&masked, crate::ui::content::markdown::options()).into_offset_iter(),
    )
    .map(|(event, range)| {
        // A price range such as `$50-$100` is not a formula: one never ends right
        // before a digit.
        let event = match event {
            Event::InlineMath(_)
                if masked
                    .as_bytes()
                    .get(range.end)
                    .is_some_and(u8::is_ascii_digit) =>
            {
                Event::Text(masked[range.clone()].to_owned().into())
            }
            event => event,
        };
        (event.into_static(), base + range.start)
    })
    .collect();
    let mut nodes = tree::parse(&events, &mut 0);
    fn hydrate(
        nodes: &mut [Node<'static>],
        source: &str,
        base: usize,
        depth: usize,
        panels: &[Panel],
    ) {
        for node in nodes {
            if let Some(panel) = panels
                .iter()
                .find(|panel| node.offset == base + panel.range.start)
            {
                node.details = Some(Details {
                    summary: panel
                        .summary
                        .as_ref()
                        .map(|range| parse(&source[range.clone()], base + range.start, depth + 1))
                        .unwrap_or_default(),
                    open: panel.open,
                });
                node.children = parse(
                    &source[panel.body.clone()],
                    base + panel.body.start,
                    depth + 1,
                );
            } else {
                hydrate(&mut node.children, source, base, depth, panels);
            }
        }
    }
    hydrate(&mut nodes, source, base, depth, &panels);
    nodes
}
