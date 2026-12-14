use super::Details;
use crate::ui::content::prose::tree::{self, Node};
use pulldown_cmark::{Event, Parser, Tag};
use regex::Regex;
use std::{ops::Range, sync::LazyLock};

static TAGS: LazyLock<Regex> = LazyLock::new(|| {
    // The names in ASCII only: folded the Unicode way, `s` also takes `ſ`, two bytes long,
    // and the tag would no longer be the eight bytes it is read as.
    Regex::new(r#"(?is)</?((?-u:details|summary))\b(?:[^<>"']|"[^"]*"|'[^']*')*>"#).unwrap()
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
            let summary = tag[1].eq_ignore_ascii_case("summary");
            let closing = whole.as_str().starts_with("</");
            let line = source[..whole.start()].rfind('\n').map_or(0, |at| at + 1);
            // A panel starts its line, as models write one; `<details>` named in a
            // sentence is text, and would otherwise fold away the rest of the reply.
            let named = !summary && !closing && !starts_line(&source[line..whole.start()]);
            (!named && !code.iter().any(|range| range.contains(&whole.start()))).then(|| TagRange {
                range: whole.range(),
                summary,
                closing,
            })
        })
        .collect()
}

/// Whether `prefix`, what a line holds before a tag, is only indentation, quote marks
/// and list markers.
fn starts_line(prefix: &str) -> bool {
    let mut rest = prefix;
    loop {
        let trimmed = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '>');
        let digits = trimmed.len()
            - trimmed
                .trim_start_matches(|c: char| c.is_ascii_digit())
                .len();
        let marker = match trimmed.strip_prefix(['-', '*', '+']) {
            Some(after) => Some(after),
            None if digits > 0 => trimmed[digits..].strip_prefix(['.', ')']),
            None => None,
        };
        match marker {
            Some(after) if after.is_empty() || after.starts_with(char::is_whitespace) => {
                rest = after;
            }
            _ => return trimmed.is_empty(),
        }
    }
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
                } else if tag.closing
                    && let Some(from) = summary_start.take()
                {
                    summary = Some((from..tag.range.start, tag.range.end));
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
    let code = verbatim(source, false, true);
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

/// Where `source` holds code or math, and with `html` raw HTML too, whose text Markdown
/// leaves as written; with `math` false, math is left out.
/// `source` with each line inside a `$$` formula that would start a list or a heading,
/// as `+ b` or `- c` going on with an equation does, turned so it does not: the mark
/// and the space after it change places, and TeX ignores the space. A list there cut
/// the formula in two and showed its pieces as text. Code is left as it is, and every
/// other byte keeps its place.
fn math_lines(source: String) -> String {
    if !source.contains("$$") {
        return source;
    }
    let code = verbatim(&source, false, false);
    let mut swaps = Vec::new();
    let mut inside = false;
    let mut at = 0;
    for line in source.split_inclusive('\n') {
        let start = at;
        at += line.len();
        if code.iter().any(|range| range.contains(&start)) {
            continue;
        }
        let rest = line.trim_start_matches(' ');
        let indent = line.len() - rest.len();
        if inside {
            if indent <= 3
                && let Some(space) = list_or_heading_mark(rest)
            {
                swaps.push(start + indent..start + indent + space + 1);
            }
            inside = !line.contains("$$");
        } else {
            inside = indent <= 3
                && rest
                    .strip_prefix("$$")
                    .is_some_and(|after| !after.contains("$$"));
        }
    }
    if swaps.is_empty() {
        return source;
    }
    let mut bytes = source.into_bytes();
    for swap in swaps {
        bytes[swap].rotate_right(1);
    }
    String::from_utf8(bytes).expect("only ASCII bytes moved")
}

/// Where the space ending a list or heading mark that starts `line` is, if one does:
/// `-`, `+` or `*`, one to six `#`, or a number with `.` or `)`.
fn list_or_heading_mark(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let space = |at: usize| matches!(bytes.get(at), Some(b' ' | b'\t'));
    let run = |of: fn(&u8) -> bool| bytes.iter().take_while(|byte| of(byte)).count();
    match bytes.first()? {
        b'-' | b'+' | b'*' => space(1).then_some(1),
        b'#' => {
            let marks = run(|byte| *byte == b'#');
            (marks <= 6 && space(marks)).then_some(marks)
        }
        b'0'..=b'9' => {
            let digits = run(u8::is_ascii_digit);
            (digits <= 9 && matches!(bytes.get(digits), Some(b'.' | b')')) && space(digits + 1))
                .then_some(digits + 1)
        }
        _ => None,
    }
}

fn verbatim(source: &str, html: bool, math: bool) -> Vec<Range<usize>> {
    let mut code = Vec::new();
    let mut code_start = None;
    for (event, range) in
        Parser::new_ext(source, crate::ui::content::markdown::options()).into_offset_iter()
    {
        match event {
            Event::Start(Tag::CodeBlock(_)) => code_start = Some(range.start),
            Event::Start(Tag::HtmlBlock) if html => code_start = Some(range.start),
            Event::End(pulldown_cmark::TagEnd::CodeBlock) => {
                if let Some(start) = code_start.take() {
                    code.push(start..range.end);
                }
            }
            Event::End(pulldown_cmark::TagEnd::HtmlBlock) if html => {
                if let Some(start) = code_start.take() {
                    code.push(start..range.end);
                }
            }
            Event::Code(_) => code.push(range),
            Event::InlineMath(_) | Event::DisplayMath(_) if math => code.push(range),
            Event::Html(_) | Event::InlineHtml(_) if html => code.push(range),
            _ => {}
        }
    }
    // A block still being written runs to the end.
    if let Some(start) = code_start {
        code.push(start..source.len());
    }
    code
}

/// Stand-ins for punctuation, one per UTF-8 length, that Markdown reads as neither
/// punctuation nor space.
const STAND_INS: [char; 4] = ['\u{1}', '\u{80}', '\u{E000}', '\u{F0000}'];

/// `source` with the punctuation just inside a `*` or `~~` run that has a letter just
/// outside it, as in `**注意：**这个` or `这是**“重要”**的`, swapped for a stand-in of the
/// same length, and where each swap was made. CommonMark lets such a run open or close
/// only beside a space or punctuation, which Chinese, written without spaces, seldom
/// has there, so the markers would otherwise show as typed. A `$` right after such a
/// mark and before a digit, a price as in `**$5** or **$10**`, is swapped too: the
/// second would otherwise close a formula the first opened, and the Markdown between
/// them would show as typed. Code, math and HTML stay as they are.
fn cjk_emphasis(source: &str) -> (String, Vec<(usize, char)>) {
    if !source.contains(['*', '~']) || source.contains(STAND_INS) {
        return (source.to_owned(), Vec::new());
    }
    let bytes = source.as_bytes();
    let mut found = Vec::new();
    let mut prices = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let delimiter = bytes[at];
        if delimiter == b'$'
            && at > 0
            && matches!(bytes[at - 1], b'*' | b'~')
            && bytes.get(at + 1).is_some_and(u8::is_ascii_digit)
        {
            prices.push(at);
        }
        if delimiter != b'*' && delimiter != b'~' {
            at += 1;
            continue;
        }
        let start = at;
        while bytes.get(at) == Some(&delimiter) {
            at += 1;
        }
        // A single `~` cannot sit inside a word, and three or more start a code block.
        if delimiter == b'~' && at - start != 2 {
            continue;
        }
        let (Some(before), Some(after)) = (
            source[..start].chars().next_back(),
            source[at..].chars().next(),
        ) else {
            continue;
        };
        // An opening run: a letter outside, punctuation inside.
        if swappable(source, at, after, before) {
            found.push(at);
        }
        // A closing one.
        let mark = start - before.len_utf8();
        if swappable(source, mark, before, after) {
            found.push(mark);
        }
    }
    if found.is_empty() && prices.is_empty() {
        return (source.to_owned(), Vec::new());
    }
    let skip = verbatim(source, true, true);
    found.retain(|at| !skip.iter().any(|range| range.contains(at)));
    // Prices are what Markdown took for math, so only code and HTML keep them.
    if !prices.is_empty() {
        let skip = verbatim(source, true, false);
        prices.retain(|at| !skip.iter().any(|range| range.contains(at)));
        found.extend(prices);
    }
    found.sort_unstable();
    found.dedup();
    let mut out = source.as_bytes().to_vec();
    let mut swaps = Vec::with_capacity(found.len());
    for at in found {
        let original = source[at..].chars().next().unwrap();
        let stand_in = STAND_INS[original.len_utf8() - 1];
        stand_in.encode_utf8(&mut out[at..at + original.len_utf8()]);
        swaps.push((at, original));
    }
    match String::from_utf8(out) {
        Ok(out) => (out, swaps),
        Err(_) => (source.to_owned(), Vec::new()),
    }
}

/// Whether `mark`, at `at` just inside a delimiter run with `outside` just beyond it,
/// keeps the run from opening or closing and can be swapped without changing anything
/// else Markdown reads: punctuation other than ASCII has no meaning there, and the ASCII
/// marks taken are ones that end a clause, and only beside a letter of another script.
fn swappable(source: &str, at: usize, mark: char, outside: char) -> bool {
    if !outside.is_alphanumeric() {
        return false;
    }
    if mark.is_ascii() {
        !outside.is_ascii()
            && matches!(mark, ':' | ',' | '.' | '?' | '!' | '%' | '"' | '\'')
            && !source[..at].ends_with('\\')
            && !(mark == '!' && source[at + 1..].starts_with('['))
    } else {
        !mark.is_alphanumeric() && !mark.is_whitespace()
    }
}

/// `text`, read from `range` of the swapped source, with each stand-in back as the mark
/// it replaced.
fn restore(text: &str, range: Range<usize>, swaps: &[(usize, char)]) -> String {
    let first = swaps.partition_point(|(at, _)| *at < range.start);
    let mut originals = swaps[first..]
        .iter()
        .take_while(|(at, _)| *at < range.end)
        .map(|(_, original)| *original);
    text.chars()
        .map(|c| {
            if STAND_INS.contains(&c) {
                originals.next().unwrap_or(c)
            } else {
                c
            }
        })
        .collect()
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
    let masked = math_lines(latex_delimiters(&String::from_utf8(masked).unwrap()));
    let (masked, swaps) = cjk_emphasis(&masked);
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
            Event::Text(text) if !swaps.is_empty() && text.contains(STAND_INS) => {
                Event::Text(restore(&text, range.clone(), &swaps).into())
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
