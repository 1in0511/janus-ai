//! OpenDocument files, as LibreOffice saves them, and EPUB books: like Office files,
//! ZIP archives of XML.

use super::{
    MAX_COLUMNS, column_name, csv, entry, tidy,
    xml::{Token, attribute, local, tokens, unescape},
    zip::Archive,
};
use std::collections::{HashMap, HashSet};

/// Elements whose text is not the document's: tracked deletions, comments, the
/// titles and descriptions of pictures.
const SKIPPED: [&str; 5] = [
    "tracked-changes",
    "annotation",
    "title",
    "desc",
    "sequence-decls",
];

/// The text of an OpenDocument text or presentation, a paragraph to a line: headings
/// marked with `#`, list items with `-` and tables as `| a | b |` rows, footnotes
/// numbered after the text; each page of a presentation as `## Slide n`, with its
/// speaker notes after it.
pub(super) fn document(archive: &Archive, budget: usize, slides: bool) -> Option<String> {
    let xml = archive.text("content.xml")?;
    let mut out = String::new();
    let mut notes: Vec<String> = Vec::new();
    // A footnote's citation and body, and a slide's speaker notes, while read.
    let (mut citation, mut note): (Option<(usize, String)>, Option<String>) = (None, None);
    let mut speaker: Option<String> = None;
    // Which of them a citation began in: a malformed one may end in another.
    let place = |note: &Option<String>, speaker: &Option<String>| match (note, speaker) {
        (Some(_), _) => 0u8,
        (None, Some(_)) => 1,
        (None, None) => 2,
    };
    let mut cited_in = 2u8;
    let mut page_notes = String::new();
    let (mut skip, mut paragraph, mut cells, mut pages) = (0usize, 0usize, 0usize, 0usize);
    let mut bullet = false;
    for token in tokens(&xml) {
        if out.len() > budget {
            break;
        }
        if skip > 0 {
            match token {
                Token::Open { empty: false, .. } => skip += 1,
                Token::Close(_) => skip -= 1,
                _ => {}
            }
            continue;
        }
        // Where text goes: a footnote's body, a slide's speaker notes or the text.
        macro_rules! target {
            () => {
                match (&mut note, &mut speaker) {
                    (Some(note), _) => note,
                    (None, Some(speaker)) => speaker,
                    (None, None) => &mut out,
                }
            };
        }
        match token {
            Token::Open {
                name,
                attributes,
                empty,
            } => match local(name) {
                skipped if SKIPPED.contains(&skipped) => skip = usize::from(!empty),
                "page" if slides => {
                    pages += 1;
                    if !out.is_empty() {
                        out.push('\n');
                    }
                    out.push_str(&format!("## Slide {pages}\n"));
                }
                "notes" if slides && !empty => speaker = Some(String::new()),
                "note-citation" => {
                    cited_in = place(&note, &speaker);
                    citation = Some((target!().len(), String::new()));
                }
                "note-body" if !empty => note = Some(String::new()),
                "list-item" => bullet = !slides,
                "h" | "p" if !empty => {
                    let target = target!();
                    if cells == 0 && !target.is_empty() && !target.ends_with('\n') {
                        target.push('\n');
                    }
                    if local(name) == "h" && cells == 0 {
                        let level = attribute(attributes, "text:outline-level")
                            .and_then(|level| level.trim().parse::<usize>().ok())
                            .unwrap_or(1)
                            .clamp(1, 6);
                        target.push_str(&"#".repeat(level));
                        target.push(' ');
                    } else if bullet && cells == 0 {
                        target.push_str("- ");
                    }
                    bullet = false;
                    paragraph += 1;
                }
                "s" if paragraph > 0 => {
                    let count = attribute(attributes, "text:c")
                        .and_then(|count| count.trim().parse::<usize>().ok())
                        .unwrap_or(1)
                        .min(64);
                    target!().push_str(&" ".repeat(count));
                }
                "tab" if paragraph > 0 => target!().push('\t'),
                "line-break" if paragraph > 0 => {
                    target!().push(if cells > 0 { ' ' } else { '\n' });
                }
                "table-row" => {
                    let target = target!();
                    if !target.is_empty() && !target.ends_with('\n') {
                        target.push('\n');
                    }
                    target.push('|');
                }
                "table-cell" | "covered-table-cell" => {
                    if empty {
                        target!().push_str("  |");
                    } else {
                        cells += 1;
                        target!().push(' ');
                    }
                }
                _ => {}
            },
            Token::Close(name) => match local(name) {
                "h" | "p" => {
                    paragraph = paragraph.saturating_sub(1);
                    target!().push(if cells > 0 { ' ' } else { '\n' });
                }
                "table-cell" | "covered-table-cell" => {
                    cells = cells.saturating_sub(1);
                    let target = target!();
                    while target.ends_with([' ', '\n']) {
                        target.pop();
                    }
                    target.push_str(" |");
                }
                "table-row" | "table" => target!().push('\n'),
                "note-citation" => {
                    if let Some((start, _)) = citation.take() {
                        let same = place(&note, &speaker) == cited_in;
                        let target = target!();
                        let mut start = if same {
                            start.min(target.len())
                        } else {
                            target.len()
                        };
                        while !target.is_char_boundary(start) {
                            start -= 1;
                        }
                        let number = target.split_off(start).trim().to_owned();
                        target.push_str(&format!("[{number}]"));
                        citation = Some((0, number));
                    }
                }
                "note-body" => {
                    if let Some(body) = note.take() {
                        let number = citation.take().map(|(_, number)| number);
                        let body = body.split_whitespace().collect::<Vec<_>>().join(" ");
                        notes.push(match number {
                            Some(number) => format!("[{number}] {body}"),
                            None => body,
                        });
                    }
                }
                "notes" if slides => {
                    page_notes = speaker.take().unwrap_or_default();
                }
                "page" if slides => {
                    let text = std::mem::take(&mut page_notes);
                    if !text.trim().is_empty() {
                        out.push_str("Notes:\n");
                        out.push_str(text.trim());
                        out.push('\n');
                    }
                }
                _ => {}
            },
            Token::Text(content) if paragraph > 0 => {
                // Spaces are written out with `text:s`; white space in the XML is one.
                let target = target!();
                for c in unescape(content).chars() {
                    if c.is_whitespace() {
                        if !target.is_empty() && !target.ends_with([' ', '\n', '\t']) {
                            target.push(' ');
                        }
                    } else {
                        target.push(c);
                    }
                }
            }
            Token::Text(_) => {}
        }
    }
    if !notes.is_empty() {
        out.push_str("\n\n## Notes\n");
        out.push_str(&notes.join("\n"));
    }
    Some(tidy(&out))
}

/// The sheets of an OpenDocument spreadsheet, as Excel's are given: one block of
/// comma-separated rows per sheet, rows and columns named as in the program.
pub(super) fn spreadsheet(archive: &Archive, budget: usize) -> Option<String> {
    let xml = archive.text("content.xml")?;
    let mut out = String::new();
    let mut sheet: Option<(String, Vec<Row>)> = None;
    let (mut row, mut row_number, mut row_repeat) = (Vec::<String>::new(), 0usize, 1usize);
    // Empty cells not yet written: most rows end in thousands of them.
    let mut gap = 0usize;
    let mut cell: Option<(String, usize)> = None;
    let (mut skip, mut paragraph) = (0usize, 0usize);
    let mut held = 0usize;
    let mut sheets = 0usize;
    for token in tokens(&xml) {
        if held > budget {
            break;
        }
        if skip > 0 {
            match token {
                Token::Open { empty: false, .. } => skip += 1,
                Token::Close(_) => skip -= 1,
                _ => {}
            }
            continue;
        }
        match token {
            Token::Open {
                name,
                attributes,
                empty,
            } => match local(name) {
                "annotation" => skip = usize::from(!empty),
                "table" => {
                    let name = attribute(attributes, "table:name").unwrap_or_default();
                    let name = unescape(&name).into_owned();
                    sheets += 1;
                    row_number = 0;
                    if empty {
                        write_sheet(&mut out, &name, &[]);
                    } else {
                        sheet = Some((name, Vec::new()));
                    }
                }
                "table-row" => {
                    row.clear();
                    gap = 0;
                    row_repeat = repeat(attributes, "table:number-rows-repeated");
                    if empty {
                        row_number += row_repeat;
                    }
                }
                "table-cell" | "covered-table-cell" => {
                    let times = repeat(attributes, "table:number-columns-repeated");
                    if empty {
                        gap = gap.saturating_add(times).min(MAX_COLUMNS);
                    } else {
                        cell = Some((String::new(), times));
                    }
                }
                "p" if cell.is_some() && !empty => {
                    if let Some((value, _)) = &mut cell
                        && !value.is_empty()
                    {
                        value.push('\n');
                    }
                    paragraph += 1;
                }
                "s" if paragraph > 0 => {
                    if let Some((value, _)) = &mut cell {
                        let count = attribute(attributes, "text:c")
                            .and_then(|count| count.trim().parse::<usize>().ok())
                            .unwrap_or(1)
                            .min(64);
                        value.push_str(&" ".repeat(count));
                    }
                }
                "tab" | "line-break" if paragraph > 0 => {
                    if let Some((value, _)) = &mut cell {
                        value.push(if local(name) == "tab" { '\t' } else { '\n' });
                    }
                }
                _ => {}
            },
            Token::Close(name) => match local(name) {
                "p" => paragraph = paragraph.saturating_sub(1),
                "table-cell" | "covered-table-cell" => {
                    if let Some((value, times)) = cell.take() {
                        if value.is_empty() {
                            gap = gap.saturating_add(times).min(MAX_COLUMNS);
                            continue;
                        }
                        let room = MAX_COLUMNS.saturating_sub(row.len());
                        let before = std::mem::take(&mut gap).min(room);
                        row.extend(std::iter::repeat_n(String::new(), before));
                        // As many as the budget has room for: a long value repeated
                        // across a whole row is otherwise copied thousands of times.
                        let times = times
                            .min(room - before)
                            .min((budget.saturating_sub(held) / (value.len() + 1)).max(1));
                        // A filled cell repeated across a row is written each time.
                        held += before + (value.len() + 1) * times;
                        row.extend(std::iter::repeat_n(value, times));
                    }
                }
                "table-row" => {
                    while row.last().is_some_and(String::is_empty) {
                        row.pop();
                    }
                    if let Some((_, rows)) = &mut sheet
                        && !row.is_empty()
                    {
                        // Rows repeated to the end of the sheet are empty; a filled one
                        // is written each time, as far as the budget goes.
                        let length = row.iter().map(|value| value.len() + 1).sum::<usize>();
                        for _ in 0..row_repeat {
                            row_number += 1;
                            rows.push((row_number, row.clone()));
                            held += length + 8;
                            if held > budget {
                                break;
                            }
                        }
                    } else {
                        row_number = row_number.saturating_add(row_repeat);
                    }
                }
                "table" => {
                    if let Some((name, rows)) = sheet.take() {
                        write_sheet(&mut out, &name, &rows);
                    }
                }
                _ => {}
            },
            Token::Text(content) if paragraph > 0 => {
                if let Some((value, _)) = &mut cell {
                    value.push_str(&unescape(content));
                }
            }
            Token::Text(_) => {}
        }
    }
    if let Some((name, rows)) = sheet.take() {
        write_sheet(&mut out, &name, &rows);
    }
    (sheets > 0).then_some(out)
}

/// A row of a sheet: its number and its cells.
type Row = (usize, Vec<String>);

/// How many times an element is repeated, by its attribute `name`.
fn repeat(attributes: &str, name: &str) -> usize {
    attribute(attributes, name)
        .and_then(|times| times.trim().parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, 1 << 20)
}

fn write_sheet(out: &mut String, name: &str, rows: &[Row]) {
    out.push_str(&format!("## Sheet: {name}\n"));
    let width = rows.iter().map(|(_, cells)| cells.len()).max().unwrap_or(0);
    if width == 0 {
        out.push_str("(empty)\n\n");
        return;
    }
    let header: Vec<String> = (0..width).map(column_name).collect();
    out.push_str(&format!("Row,{}\n", header.join(",")));
    for (number, cells) in rows {
        let cells: Vec<String> = cells.iter().map(|value| csv(value)).collect();
        out.push_str(&format!("{number},{}\n", cells.join(",")));
    }
    out.push('\n');
}

/// The chapters of an EPUB book in reading order, after its title.
pub(super) fn book(archive: &Archive, budget: usize) -> Option<String> {
    let package = archive
        .text("META-INF/container.xml")
        .and_then(|xml| {
            tokens(&xml).find_map(|token| match token {
                Token::Open {
                    name, attributes, ..
                } if local(name) == "rootfile" => {
                    attribute(attributes, "full-path").map(|path| unescape(&path).into_owned())
                }
                _ => None,
            })
        })
        .or_else(|| {
            archive
                .names()
                .find(|name| name.to_ascii_lowercase().ends_with(".opf"))
                .map(String::from)
        })?;
    let opf = archive.text(&package)?;
    let folder = package.rsplit_once('/').map_or("", |(folder, _)| folder);
    let mut items: HashMap<String, String> = HashMap::new();
    let mut spine: Vec<String> = Vec::new();
    let (mut title, mut in_title) = (String::new(), false);
    for token in tokens(&opf) {
        match token {
            Token::Open {
                name,
                attributes,
                empty,
            } => match local(name) {
                "item" => {
                    let kind = attribute(attributes, "media-type").unwrap_or_default();
                    if let (Some(id), Some(href)) =
                        (attribute(attributes, "id"), attribute(attributes, "href"))
                        && kind.contains("html")
                    {
                        let href = unescape(&href);
                        let href = href.split('#').next().unwrap_or_default();
                        items.insert(id.into_owned(), entry(folder, &percent_decoded(href)));
                    }
                }
                "itemref" => {
                    if let Some(id) = attribute(attributes, "idref") {
                        spine.push(id.into_owned());
                    }
                }
                "title" if title.is_empty() => in_title = !empty,
                _ => {}
            },
            Token::Close(name) if local(name) == "title" => in_title = false,
            Token::Text(content) if in_title => title.push_str(&unescape(content)),
            Token::Text(_) | Token::Close(_) => {}
        }
    }
    let mut out = String::new();
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if !title.is_empty() {
        out.push_str(&format!("# {title}\n\n"));
    }
    let mut read = HashSet::new();
    for id in spine {
        if out.len() > budget {
            break;
        }
        let Some(path) = items.get(&id) else {
            continue;
        };
        if !read.insert(path.clone()) {
            continue;
        }
        let Some(html) = archive.text(path) else {
            continue;
        };
        let text = crate::workspace::tools::html_text(&html);
        if !text.trim().is_empty() {
            out.push_str(text.trim());
            out.push_str("\n\n");
        }
    }
    (!read.is_empty()).then_some(out)
}

/// A path in a URL with its `%20`-style escapes undone.
fn percent_decoded(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%'
            && let Some(value) = path
                .get(at + 1..at + 3)
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            out.push(value);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
