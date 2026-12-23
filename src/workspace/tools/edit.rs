//! Finding the text an edit names in a file and putting other text in its place, with
//! where that then stands, for the result to tell.

use super::{
    MAX_FILE_BYTES,
    files::{to_crlf, uses_crlf},
    flag, string,
};
use serde_json::{Value, json};
use std::{borrow::Cow, collections::HashMap, ops::Range};

/// A text with replacements made in it.
pub(super) struct Edited {
    pub text: String,
    /// The bytes each took in the text before, and those that stand there now, in order.
    made: Vec<(Range<usize>, Range<usize>)>,
}

/// `before` with each of `parts`, places in order and apart, replaced by its text.
pub(super) fn replaced<'a>(
    before: &str,
    parts: impl IntoIterator<Item = (Range<usize>, Cow<'a, str>)>,
) -> Result<Edited, String> {
    let mut text = String::with_capacity(before.len());
    let mut made = Vec::new();
    let mut copied = 0;
    for (old, new) in parts {
        text.push_str(&before[copied..old.start]);
        let start = text.len();
        text.push_str(&new);
        copied = old.end;
        made.push((old, start..text.len()));
        // Said before it is built whole: a short text put for each of many matches can
        // come to far more than memory holds.
        if text.len() > MAX_FILE_BYTES {
            return Err(too_large_after());
        }
    }
    text.push_str(&before[copied..]);
    Ok(Edited { text, made })
}

/// Where the text the edits to a file wrote stands in it.
#[derive(Default)]
pub(super) struct Places {
    places: Vec<Range<usize>>,
    pub replacements: usize,
}

impl Places {
    /// Takes in one more edit, which may have moved what the ones before it wrote.
    pub(super) fn add(&mut self, edited: &Edited) {
        for place in &mut self.places {
            *place = moved(place.start, &edited.made, false)..moved(place.end, &edited.made, true);
        }
        self.places
            .extend(edited.made.iter().map(|(_, new)| new.clone()));
        self.places.sort_by_key(|place| (place.start, place.end));
        self.replacements += edited.made.len();
    }

    /// Tells in a result what the edits that made `after` of `before` did.
    pub(super) fn tell(&self, before: &str, after: &str, output: &mut Value) {
        let (added, removed) = crate::domain::changes::line_counts(before, after);
        output["replacements"] = json!(self.replacements);
        output["at_lines"] = json!(self.lines(after));
        output["lines_added"] = json!(added);
        output["lines_removed"] = json!(removed);
    }

    /// The lines they take up in `after`, the text all of the edits left.
    pub(super) fn lines(&self, after: &str) -> String {
        lines_at(after, &self.places)
    }
}

/// Where what was at `at` is once the replacements in `made` are done: at the start of
/// the text put in its place, or with `end` at that text's end, where it was replaced.
fn moved(at: usize, made: &[(Range<usize>, Range<usize>)], end: bool) -> usize {
    let done = made.partition_point(|(old, _)| old.end <= at);
    match made.get(done) {
        Some((old, new)) if old.start < at => match end {
            true => new.end,
            false => new.start,
        },
        _ => match done.checked_sub(1) {
            Some(last) => at - made[last].0.end + made[last].1.end,
            None => at,
        },
    }
}

/// How many places or lines a result names before it only counts them.
const NAMED: usize = 10;

/// The lines `places`, in order, take up in `text`, as `12-14, 40`: stretches that touch
/// as one, and the first few of them. Where text was only taken out, the line it was at.
fn lines_at(text: &str, places: &[Range<usize>]) -> String {
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let (mut at, mut line) = (0, 1);
    for place in places {
        // The line break at its end belongs to its last line.
        let end = match !place.is_empty() && text[..place.end].ends_with('\n') {
            true => place.end - 1,
            false => place.end,
        };
        let mut line_at = |to: usize| {
            if to > at {
                line += text[at..to].matches('\n').count();
                at = to;
            }
            line
        };
        let (first, last) = (line_at(place.start), line_at(end));
        match spans.last_mut() {
            Some(span) if first <= span.1 + 1 => span.1 = span.1.max(last),
            _ => spans.push((first, last)),
        }
    }
    let mut named: Vec<String> = spans
        .iter()
        .take(NAMED)
        .map(|(first, last)| match first == last {
            true => first.to_string(),
            false => format!("{first}-{last}"),
        })
        .collect();
    if let Some(last) = named.last_mut()
        && spans.len() > NAMED
    {
        *last += &format!(" and {} more", spans.len() - NAMED);
    }
    named.join(", ")
}

pub(super) fn edited(before: &str, args: &Value) -> Result<Edited, String> {
    edited_by(before, args, true)
}

/// `edited`; with `by_number` false, `read_file` line numbers in `old_text` do not pick
/// the place, as in a batch where earlier edits to the file have moved its lines since
/// they were read.
pub(super) fn edited_by(before: &str, args: &Value, by_number: bool) -> Result<Edited, String> {
    let old = string(args, "old_text")?;
    let new = string(args, "new_text")?;
    if old.is_empty() {
        return Err(t!(
            "old_text 不能为空；创建或完全替换文件请用 write_file",
            "old_text cannot be empty; use write_file to create or fully replace a file"
        )
        .into());
    }
    let same = || -> String {
        t!(
            "old_text 和 new_text 相同，没有可改的内容；请在 new_text 里写出改后的文字",
            "old_text and new_text are the same, so there is nothing to change; give the text as it should become in new_text"
        )
        .into()
    };
    if old == new {
        return Err(same());
    }
    let edited = edit_text(before, old, new, flag(args, "replace_all"), by_number)?;
    if edited.text.len() > MAX_FILE_BYTES {
        return Err(too_large_after());
    }
    if edited.text == before {
        return Err(same());
    }
    Ok(edited)
}

fn too_large_after() -> String {
    t!("修改后的文件超过 1 MiB", "The modified file exceeds 1 MiB").into()
}

/// `text` edited by `edit` without its byte order mark, which read_file does not show,
/// and with the mark kept.
pub(super) fn with_mark(
    text: &str,
    edit: impl FnOnce(&str) -> Result<Edited, String>,
) -> Result<Edited, String> {
    const MARK: char = '\u{feff}';
    let Some(body) = text.strip_prefix(MARK) else {
        return edit(text);
    };
    let mut edited = edit(body)?;
    edited.text.insert(0, MARK);
    for place in edited.made.iter_mut().flat_map(|(old, new)| [old, new]) {
        *place = place.start + MARK.len_utf8()..place.end + MARK.len_utf8();
    }
    Ok(edited)
}

/// `before` with `old` replaced by `new`: as written; else in the file's CRLF line
/// endings, which `read_file` does not show; else whole lines with the spaces at their
/// ends left out; else, when `old` was copied with `read_file`'s line numbers, the lines
/// those numbers name.
fn edit_text(
    before: &str,
    old: &str,
    new: &str,
    all: bool,
    by_number: bool,
) -> Result<Edited, String> {
    // In a CRLF file the CRLF spelling goes first: old text that begins or ends with a
    // line break matches the `\n` of a `\r\n` as written, and would leave its `\r`.
    let tries = if uses_crlf(before) {
        [(to_crlf(old), to_crlf(new)), (old.to_owned(), to_crlf(new))]
    } else {
        [
            (old.to_owned(), new.to_owned()),
            (to_crlf(old), to_crlf(new)),
        ]
    };
    for (old_text, new_text) in tries {
        let Some(edited) = exact_edit(before, &old_text, &new_text, all)? else {
            continue;
        };
        let at = edited.made[0].0.start;
        // Lines found partway through another line, as `x = 1\n` at the end of
        // `max = 1`, while the line meant has spaces at its end that read_file does not
        // show: which one is meant is asked rather than guessed.
        if !all && old_text.contains('\n') && !starts_line(before, at) {
            let line = line_of(before, at);
            let lines = line_spans(before);
            let (wanted, _) = wanted_lines(old);
            let elsewhere = matching_lines(before, &lines, &wanted, |line, want| {
                line.trim_end() == want.trim_end()
            });
            if let Some(other) = elsewhere.into_iter().find(|&other| other + 1 != line)
                && !wanted.iter().all(|line| line.trim().is_empty())
            {
                return Err(tf!(
                    "old_text 匹配 2 处：第 {} 行的中间，以及忽略行尾空白后的第 {} 行；请补充唯一上下文",
                    "old_text matches 2 places: partway through line {}, and at line {} when spaces at line ends are ignored; add context to make it unique",
                    line,
                    other + 1
                ));
            }
        }
        return Ok(edited);
    }
    let old = old.replace("\r\n", "\n");
    let new = new.replace("\r\n", "\n");
    if let Some(edited) = loose_edit(before, &old, &new, all)? {
        return Ok(edited);
    }
    let Some((first, plain_old)) = without_line_numbers(&old) else {
        return Err(missing(before, &old, old_text()));
    };
    if plain_old.trim().is_empty() {
        return Err(t!(
            "old_text 去掉行号后是空的；请写出要替换的原文",
            "old_text is empty without its line numbers; give the text to replace"
        )
        .into());
    }
    let plain_new = match without_line_numbers(&new) {
        Some((_, plain)) => plain,
        None if new
            .split('\n')
            .any(|line| without_line_numbers(line).is_some()) =>
        {
            return Err(t!(
                "old_text 带着 read_file 的行号，new_text 却只有部分行带行号；请去掉行号重写两者",
                "old_text has read_file's line numbers but only some lines of new_text do; write both again without them"
            )
            .into());
        }
        None => new,
    };
    // The numbers say which lines are meant, unless every match is.
    if !all
        && by_number
        && let Some(edited) = edit_at_line(before, first, &plain_old, &plain_new)?
    {
        return Ok(edited);
    }
    // The numbers are from an earlier read and the lines may have moved since; numbered
    // text is whole lines, so only whole lines match.
    if let Some(edited) = loose_edit(before, &plain_old, &plain_new, all)? {
        return Ok(edited);
    }
    Err(missing(before, &plain_old, old_text()))
}

/// `old` replaced where it is in `before` exactly; `None` when it is not there.
fn exact_edit(before: &str, old: &str, new: &str, all: bool) -> Result<Option<Edited>, String> {
    let found = occurrences(before, old);
    match found.len() {
        0 => Ok(None),
        count if count > 1 && !all => {
            let (mut at, mut line) = (0, 1);
            let lines = found.iter().map(|&place| {
                line += before[at..place].matches('\n').count();
                at = place;
                line
            });
            Err(tf!(
                "old_text 匹配 {count} 处（第 {} 行），请补充唯一上下文或设置 replace_all",
                "old_text matches {count} places, at lines {}; add context to make it unique or set replace_all",
                listed(lines)
            ))
        }
        _ => {
            // A match that overlaps an earlier one is left for it.
            let mut next = 0;
            let parts = found.into_iter().filter_map(|at| {
                let free = at >= next;
                if free {
                    next = at + old.len();
                }
                free.then_some((at..at + old.len(), Cow::Borrowed(new)))
            });
            replaced(before, parts).map(Some)
        }
    }
}

/// The numbers of `lines`, in order, each once and the first few of them.
pub(super) fn listed(lines: impl Iterator<Item = usize>) -> String {
    let mut named: Vec<String> = Vec::new();
    let mut last = None;
    for line in lines.filter(|line| last.replace(*line) != Some(*line)) {
        if named.len() == NAMED {
            named.push("…".into());
            break;
        }
        named.push(line.to_string());
    }
    named.join(", ")
}

/// Where `pattern` is found in `text`, overlapping places too: `}\n}\n` is in
/// `}\n}\n}\n` twice, which counting only whole matches takes for once, so the edit
/// would land on the first without a word.
fn occurrences(text: &str, pattern: &str) -> Vec<usize> {
    let Some(step) = pattern.chars().next().map(char::len_utf8) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    let mut start = 0;
    while let Some(at) = text[start..].find(pattern) {
        found.push(start + at);
        start += at + step;
    }
    found
}

/// Whether `at` in `text` is where a line starts, or after only its indent.
fn starts_line(text: &str, at: usize) -> bool {
    let line = text[..at].rsplit('\n').next().unwrap_or_default();
    line.chars().all(|c| c == ' ' || c == '\t')
}

/// The number of the line `at` in `text` is on, from 1.
fn line_of(text: &str, at: usize) -> usize {
    text[..at].matches('\n').count() + 1
}

/// `text` without the `N: ` that `read_file` puts before each line, when every line
/// that has text starts with one and the numbers count up one at a time; with the
/// first number.
fn without_line_numbers(text: &str) -> Option<(u64, String)> {
    let mut first = None;
    let mut expected: Option<u64> = None;
    let mut lines = Vec::new();
    for line in text.split('\n') {
        let digits = line.bytes().take_while(u8::is_ascii_digit).count();
        let rest = &line[digits..];
        let rest = rest
            .strip_prefix(": ")
            .or_else(|| rest.strip_prefix(':').filter(|rest| rest.trim().is_empty()));
        let (Some(rest), Ok(number)) = (rest, line[..digits].parse::<u64>()) else {
            if line.trim().is_empty() {
                lines.push(line);
                continue;
            }
            return None;
        };
        if expected.is_some_and(|expected| expected != number) {
            return None;
        }
        first.get_or_insert(number);
        expected = Some(number.checked_add(1)?);
        lines.push(rest);
    }
    first.map(|first| (first, lines.join("\n")))
}

/// The lines of `old`, without the newline that ends the last one.
fn wanted_lines(old: &str) -> (Vec<&str>, bool) {
    let whole = old.ends_with('\n');
    let mut wanted: Vec<&str> = old.split('\n').collect();
    if whole {
        wanted.pop();
    }
    (wanted, whole)
}

/// `new` in the line endings of the line at `span`, or of the file for a last line
/// without one.
fn ending_of(before: &str, span: (usize, usize, usize), new: &str) -> String {
    let crlf = if span.1 == span.2 {
        uses_crlf(before)
    } else {
        before[span.1..span.2].starts_with('\r')
    };
    if crlf { to_crlf(new) } else { new.to_owned() }
}

/// The lines from line `first` (counted from 1) replaced, when they read as `old` with
/// spaces at line ends left out.
fn edit_at_line(before: &str, first: u64, old: &str, new: &str) -> Result<Option<Edited>, String> {
    let lines = line_spans(before);
    let (wanted, whole) = wanted_lines(old);
    let Some(spans) = usize::try_from(first)
        .ok()
        .and_then(|first| first.checked_sub(1))
        .and_then(|start| lines.get(start..start.checked_add(wanted.len())?))
    else {
        return Ok(None);
    };
    let same = spans
        .iter()
        .zip(&wanted)
        .all(|(span, want)| before[span.0..span.1].trim_end() == want.trim_end());
    if !same {
        return Ok(None);
    }
    let last = spans[spans.len() - 1];
    let end = if whole { last.2 } else { last.1 };
    let new = ending_of(before, spans[0], new).into();
    replaced(before, [(spans[0].0..end, new)]).map(Some)
}

/// Text shown back to the model from the file: at most this many bytes.
const SHOWN_BYTES: usize = 4096;

/// An edit whose `old` is not in `before` as written. Models often get the whitespace
/// at the ends of lines wrong, so whole lines that match with it left out are replaced,
/// each in the line endings of the lines it replaces; `None` when no lines match so.
fn loose_edit(before: &str, old: &str, new: &str, all: bool) -> Result<Option<Edited>, String> {
    let lines = line_spans(before);
    let (wanted, whole) = wanted_lines(old);
    if wanted.iter().all(|line| line.trim().is_empty()) {
        return Ok(None);
    }
    let mut starts = matching_lines(before, &lines, &wanted, |line, want| {
        line.trim_end() == want.trim_end()
    });
    if starts.len() > 1 && !all {
        return Err(tf!(
            "old_text 忽略行尾空白后匹配 {} 处（第 {} 行），请补充唯一上下文或设置 replace_all",
            "old_text matches {} places when spaces at line ends are ignored, at lines {}; add context to make it unique or set replace_all",
            starts.len(),
            listed(starts.iter().map(|start| start + 1))
        ));
    }
    if starts.is_empty() {
        return Ok(None);
    }
    // Matches that overlap an earlier one are left for it.
    let mut next = 0;
    starts.retain(|&start| {
        let free = start >= next;
        if free {
            next = start + wanted.len();
        }
        free
    });
    let parts = starts.into_iter().map(|start| {
        let last = lines[start + wanted.len() - 1];
        let end = if whole { last.2 } else { last.1 };
        let new = ending_of(before, lines[start], new);
        (lines[start].0..end, new.into())
    });
    replaced(before, parts).map(Some)
}

/// Where the lines of `before` read as `wanted`, by `same`.
fn matching_lines(
    before: &str,
    lines: &[(usize, usize, usize)],
    wanted: &[&str],
    same: fn(&str, &str) -> bool,
) -> Vec<usize> {
    (0..lines.len().saturating_sub(wanted.len().saturating_sub(1)))
        .filter(|&start| {
            wanted.iter().enumerate().all(|(offset, want)| {
                lines
                    .get(start + offset)
                    .is_some_and(|span| same(&before[span.0..span.1], want))
            })
        })
        .collect()
}

/// Characters that read like a plain space, quote or ASCII sign without being one.
fn look_alike(c: char) -> bool {
    matches!(
        c,
        '\u{a0}'
            | '\u{2007}'
            | '\u{202f}'
            | '\u{3000}'
            | '\u{200b}'
            | '\u{feff}'
            | '\u{2018}'
            | '\u{2019}'
            | '\u{201c}'
            | '\u{201d}'
            | '\u{2010}'..='\u{2015}'
            | '\u{2212}'
            | '\t'
            | '\u{ff01}'..='\u{ff5e}'
    )
}

/// `line` with look-alike characters as the plain ones they look like.
pub(super) fn plain(line: &str) -> String {
    line.chars()
        .filter_map(|c| match c {
            '\u{200b}' | '\u{feff}' => None,
            '\u{a0}' | '\u{2007}' | '\u{202f}' | '\u{3000}' => Some(' '),
            '\u{2018}' | '\u{2019}' => Some('\''),
            '\u{201c}' | '\u{201d}' => Some('"'),
            '\u{2010}'..='\u{2015}' | '\u{2212}' => Some('-'),
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0),
            c => Some(c),
        })
        .collect()
}

/// `plain`, with tabs as spaces and runs of spaces as one.
fn fold(line: &str) -> String {
    let mut folded = String::new();
    for c in plain(line).replace('\t', " ").chars() {
        if !(c == ' ' && (folded.is_empty() || folded.ends_with(' '))) {
            folded.push(c);
        }
    }
    folded.trim_end().to_owned()
}

/// What an edit's text is called where it is not found, spaced as Chinese text has it.
fn old_text() -> &'static str {
    t!(" old_text ", "old_text")
}

/// Why `old`, which the model knows as `what`, is not in `before`. Lines that match only
/// with their indentation left out are not guessed at: the error shows how they read in
/// the file, so the next try can copy them, and so does a first line found on its own.
pub(super) fn missing(before: &str, old: &str, what: &str) -> String {
    let not_found = || -> String {
        tf!(
            "未找到{what}原文，文件可能已变化，请重新读取",
            "{what} was not found; the file may have changed, read it again"
        )
    };
    let lines = line_spans(before);
    let (wanted, _) = wanted_lines(old);
    if lines.is_empty() || wanted.iter().all(|line| line.trim().is_empty()) {
        return not_found();
    }
    let line = |index: usize| &before[lines[index].0..lines[index].1];
    let shown = |start: usize, count: usize| -> String {
        let end = (start + count).min(lines.len());
        let text = &before[lines[start].0..lines[end - 1].1];
        let mut cut = text.len().min(SHOWN_BYTES);
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        if cut < text.len() {
            format!("{}\n…", &text[..cut])
        } else {
            text.to_owned()
        }
    };
    let indented = matching_lines(before, &lines, &wanted, |line, want| {
        line.trim() == want.trim()
    });
    if let [start] = indented[..] {
        return tf!(
            "未找到{what}原文；忽略缩进后它在第 {}–{} 行。请按文件里的原样（包括缩进）重写：\n{}",
            "{what} was not found as written; with indentation ignored it is at lines {}–{}. Write {what} again exactly as the file has it, indentation included:\n{}",
            start + 1,
            start + wanted.len(),
            shown(start, wanted.len())
        );
    }
    // Characters that look alike but differ, which reading the file again does not
    // show: a no-break or full-width space, curly quotes, full-width punctuation.
    let folded = matching_lines(before, &lines, &wanted, |line, want| {
        fold(line) == fold(want)
    });
    if let [start] = folded[..] {
        let file: std::collections::BTreeSet<char> = (start..start + wanted.len())
            .flat_map(|index| line(index).chars())
            .filter(|c| look_alike(*c))
            .collect();
        let given: std::collections::BTreeSet<char> = wanted
            .iter()
            .flat_map(|line| line.chars())
            .filter(|c| look_alike(*c))
            .collect();
        let named = |chars: std::collections::BTreeSet<&char>| {
            chars
                .into_iter()
                .map(|c| format!("U+{:04X}", *c as u32))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let (only_file, only_given) = (
            named(file.difference(&given).collect()),
            named(given.difference(&file).collect()),
        );
        if !only_file.is_empty() || !only_given.is_empty() {
            return tf!(
                "未找到{what}原文；它在第 {}–{} 行，但有看起来一样、编码不同的字符。文件里有：{}；你写的有：{}。请按文件里的字符重写（在 JSON 里写成 \\u00a0 这样的转义）。",
                "{what} was not found as written; it is at lines {}–{}, but with characters that look alike and differ. The file has: {}; {what} has: {}. Write {what} again with the file's characters (escaped in the JSON, as \\u00a0).",
                start + 1,
                start + wanted.len(),
                if only_file.is_empty() {
                    "-"
                } else {
                    &only_file
                },
                if only_given.is_empty() {
                    "-"
                } else {
                    &only_given
                }
            );
        }
    }
    // The first line that says something, found once on its own: show what follows it.
    if let Some((offset, first)) = wanted
        .iter()
        .enumerate()
        .find(|(_, want)| want.trim().chars().count() >= 4)
    {
        let hits: Vec<usize> = (0..lines.len())
            .filter(|&index| line(index).trim() == first.trim())
            .collect();
        if let [hit] = hits[..]
            && hit >= offset
        {
            return tf!(
                "未找到{what}原文；它的第 {} 行在文件第 {} 行，但后面的内容不同。文件里那一段是：\n{}",
                "{what} was not found; its line {} is line {} of the file, but what follows differs. That part of the file reads:\n{}",
                offset + 1,
                hit + 1,
                shown(hit - offset, wanted.len())
            );
        }
    }
    let Some(start) = closest(before, &lines, &wanted) else {
        return not_found();
    };
    tf!(
        "未找到{what}原文。最接近的是第 {}–{} 行，那里是：\n{}\n请按文件里的原样重写。",
        "{what} was not found. The closest place is lines {}–{}, which read:\n{}\nWrite {what} as the file has it.",
        start + 1,
        (start + wanted.len()).min(lines.len()),
        shown(start, wanted.len())
    )
}

/// Which line of `before` the place most like `wanted` starts at: where most of its
/// lines stand, else where the longest of them reads nearly as given. None where
/// nothing much like it is there.
fn closest(before: &str, lines: &[(usize, usize, usize)], wanted: &[&str]) -> Option<usize> {
    /// How much alike two texts are at least, for one to be named for the other.
    const ALIKE: f64 = 0.6;
    /// How many places at most are looked at in full.
    const PLACES: usize = 50;
    let line = |index: usize| before[lines[index].0..lines[index].1].trim();
    // A brace or `else` is found all over: short lines say nothing of the place.
    let mut offsets: HashMap<&str, Vec<usize>> = HashMap::new();
    for (offset, want) in wanted.iter().enumerate() {
        let known = offsets.entry(want.trim()).or_default();
        if want.trim().chars().count() >= 4 && known.len() < PLACES {
            known.push(offset);
        }
    }
    // Each line found speaks for where the first one would then be, by its length.
    let mut votes: HashMap<usize, usize> = HashMap::new();
    for index in 0..lines.len() {
        for offset in offsets.get(line(index)).into_iter().flatten() {
            if let Some(start) = index.checked_sub(*offset) {
                *votes.entry(start).or_default() += line(index).len();
            }
        }
    }
    let most = votes.values().max().copied().unwrap_or(0);
    let mut starts: Vec<usize> = votes
        .into_iter()
        .filter(|(_, count)| *count == most)
        .map(|(start, _)| start)
        .collect();
    starts.sort_unstable();
    starts.truncate(PLACES);
    if starts.is_empty() {
        let (offset, longest) = wanted
            .iter()
            .enumerate()
            .map(|(offset, want)| (offset, want.trim()))
            .max_by_key(|(_, want)| want.len())?;
        let pairs = Pairs::of(longest);
        let best = (0..lines.len())
            .map(|index| (index, pairs.alike(line(index))))
            .max_by(|(_, a), (_, b)| a.total_cmp(b))?;
        starts.extend(
            Some(best)
                .filter(|(_, alike)| *alike >= ALIKE)
                .and_then(|(index, _)| index.checked_sub(offset)),
        );
    }
    let pairs = Pairs::of(&wanted.join("\n"));
    let (start, alike) = starts
        .into_iter()
        .map(|start| {
            let end = (start + wanted.len()).min(lines.len());
            let text = &before[lines[start].0..lines[end - 1].1];
            (start, pairs.alike(text))
        })
        .max_by(|(_, a), (_, b)| a.total_cmp(b))?;
    (alike >= ALIKE).then_some(start)
}

/// The characters of a text in pairs, to tell how much alike another is: spaces count
/// for nothing, and the order of the words for little.
struct Pairs {
    counts: HashMap<(char, char), usize>,
    total: usize,
}

impl Pairs {
    fn of(text: &str) -> Self {
        let mut counts = HashMap::new();
        let mut total = 0;
        for pair in Self::pairs(text) {
            *counts.entry(pair).or_default() += 1;
            total += 1;
        }
        Self { counts, total }
    }

    fn pairs(text: &str) -> impl Iterator<Item = (char, char)> + '_ {
        let seen = || text.chars().filter(|c| !c.is_whitespace());
        seen().zip(seen().skip(1))
    }

    /// From 0, nothing in common, to 1, the same but for spaces.
    fn alike(&self, text: &str) -> f64 {
        // Counted as they come, and no further than a text as long could be alike.
        let mut left: HashMap<(char, char), usize> = HashMap::new();
        let (mut shared, mut total) = (0, 0);
        for pair in Self::pairs(text).take(self.total * 4 + 1) {
            total += 1;
            if let Some(count) = self.counts.get(&pair) {
                let used = left.entry(pair).or_default();
                if *used < *count {
                    *used += 1;
                    shared += 1;
                }
            }
        }
        match self.total + total {
            0 => 0.0,
            all => (2 * shared) as f64 / all as f64,
        }
    }
}

/// Each line of `text`: where it starts, where its text ends (before `\r\n` or `\n`),
/// and where the next line starts.
pub(super) fn line_spans(text: &str) -> Vec<(usize, usize, usize)> {
    let mut spans = Vec::new();
    let mut start = 0;
    for (at, _) in text.match_indices('\n') {
        let end = if at > start && text.as_bytes()[at - 1] == b'\r' {
            at - 1
        } else {
            at
        };
        spans.push((start, end, at + 1));
        start = at + 1;
    }
    if start < text.len() {
        spans.push((start, text.len(), text.len()));
    }
    spans
}
