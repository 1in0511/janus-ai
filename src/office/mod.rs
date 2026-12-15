//! The text of Word, Excel and PowerPoint files, so any model can read them.
//!
//! Office files are ZIP archives of XML. Word documents keep their headings, lists
//! and tables (as Markdown-like lines); workbooks become one block of comma-separated
//! rows per sheet, numbered as in Excel; presentations give each slide's text and
//! speaker notes in the order they are shown; Word footnotes, endnotes and comments
//! follow the document, numbered where they are referred to. OpenDocument files, as
//! LibreOffice saves them, are read the same way, EPUB books chapter by chapter, RTF
//! files as TextEdit and WordPad save them, and Word, Excel and PowerPoint files from
//! before 2007.

mod bundle;
mod compound;
mod dates;
mod doc;
mod mail;
pub(crate) mod notebook;
mod open;
mod ppt;
mod rtf;
mod tar;

/// A number cell as Excel shows it in General format where the file keeps the noise of
/// floating point, as 0.1 + 0.2 is kept as 0.30000000000000004; any other as written,
/// so an ID of 18 digits keeps its last ones and 6.02E+23 keeps its exponent.
fn general(number: String) -> String {
    let text = number.trim();
    let digits = text.bytes().filter(u8::is_ascii_digit).count();
    if text.contains('.')
        && !text.contains(['e', 'E'])
        && digits > 15
        && let Ok(value) = text.parse::<f64>()
    {
        return xls::number(value);
    }
    number
}

/// Text as Excel keeps it, with characters XML cannot hold, as a carriage return,
/// written `_x000D_`, and an underscore that starts such a code written `_x005F_`.
fn excel_text(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains("_x") {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("_x") {
        out.push_str(&rest[..at]);
        let code = &rest[at..];
        let escaped = code
            .get(2..6)
            .filter(|_| code.as_bytes().get(6) == Some(&b'_'))
            .filter(|hex| hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .and_then(|hex| u32::from_str_radix(hex, 16).ok())
            .and_then(char::from_u32);
        match escaped {
            Some(character) => {
                out.push(character);
                rest = &code[7..];
            }
            None => {
                out.push_str("_x");
                rest = &code[2..];
            }
        }
    }
    out.push_str(rest);
    std::borrow::Cow::Owned(out)
}

#[cfg(test)]
pub(crate) mod tests;
mod xls;
mod xml;
pub(crate) mod zip;

use std::{collections::HashMap, sync::LazyLock};
use xml::{Token, attribute, local, tokens, unescape};
use zip::Archive;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Kind {
    Word,
    Excel,
    PowerPoint,
    /// OpenDocument text, spreadsheet and presentation.
    OpenText,
    OpenSheet,
    OpenSlides,
    Epub,
    Rtf,
    /// Word 97–2003.
    Doc,
    /// Excel 97–2003.
    Xls,
    /// PowerPoint 97–2003.
    Ppt,
    /// An email message as mail programs save it (`.eml`).
    Email,
    /// An Outlook message (`.msg`).
    Outlook,
    /// A ZIP archive, its files listed and read.
    Zip,
    Tar,
    Gzip,
}

impl Kind {
    /// Whether `bytes` are a file of this kind, rather than its text kept as it is.
    pub(crate) fn holds(self, bytes: &[u8]) -> bool {
        match self {
            Kind::Rtf => bytes.starts_with(b"{\\rtf"),
            // Word saves RTF and web pages under `.doc` too, Excel web pages and XML
            // under `.xls`, and some sites give newer files the older names.
            Kind::Doc | Kind::Xls => {
                compound::compound(bytes)
                    || self == Kind::Doc && bytes.starts_with(b"{\\rtf")
                    || bytes.starts_with(b"PK\x03\x04")
                    || markup(bytes)
            }
            Kind::Ppt => compound::compound(bytes) || bytes.starts_with(b"PK\x03\x04"),
            Kind::Outlook => compound::compound(bytes),
            Kind::Zip => bytes.starts_with(b"PK\x03\x04"),
            Kind::Tar => tar::header(bytes),
            Kind::Gzip => bytes.starts_with(b"\x1f\x8b"),
            Kind::Email => mail::message_like(bytes),
            // Office keeps one saved with a password in the older kind of file.
            Kind::Word | Kind::Excel | Kind::PowerPoint => {
                bytes.starts_with(b"PK\x03\x04") || compound::compound(bytes)
            }
            _ => bytes.starts_with(b"PK\x03\x04"),
        }
    }
}

/// The kind of Office file `name` is, by its extension.
pub(crate) fn kind(name: &str) -> Option<Kind> {
    let extension = name.rsplit_once('.')?.1.to_ascii_lowercase();
    match extension.as_str() {
        "docx" | "docm" => Some(Kind::Word),
        "xlsx" | "xlsm" => Some(Kind::Excel),
        "pptx" | "pptm" => Some(Kind::PowerPoint),
        "odt" | "ott" => Some(Kind::OpenText),
        "ods" | "ots" => Some(Kind::OpenSheet),
        "odp" | "otp" => Some(Kind::OpenSlides),
        "epub" => Some(Kind::Epub),
        "rtf" => Some(Kind::Rtf),
        "doc" | "dot" => Some(Kind::Doc),
        "xls" | "xlt" => Some(Kind::Xls),
        "ppt" | "pps" | "pot" => Some(Kind::Ppt),
        "eml" => Some(Kind::Email),
        "msg" => Some(Kind::Outlook),
        "zip" => Some(Kind::Zip),
        "tar" => Some(Kind::Tar),
        "gz" | "tgz" => Some(Kind::Gzip),
        _ => None,
    }
}

/// Whether `bytes` start as a web page or XML file does, after any byte order mark and
/// white space.
fn markup(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    bytes.iter().find(|byte| !byte.is_ascii_whitespace()) == Some(&b'<')
}

/// The text of a web page, Excel 2003 XML workbook or plain text file named `.doc` or
/// `.xls`.
fn web_page(bytes: &[u8], budget: usize) -> Option<String> {
    // Binary files, such as Excel 4 workbooks, are not text; UTF-16 text is.
    if bytes.contains(&0) && !bytes.starts_with(b"\xff\xfe") && !bytes.starts_with(b"\xfe\xff") {
        return None;
    }
    let page = match std::str::from_utf8(bytes) {
        Ok(page) => page.to_owned(),
        Err(_) => crate::platform::encoding::decode(bytes)?.0,
    };
    let page = page.trim_start_matches('\u{feff}');
    let head = page
        .chars()
        .take(2048)
        .collect::<String>()
        .to_ascii_lowercase();
    if head.contains("urn:schemas-microsoft-com:office:spreadsheet") {
        Some(workbook(&xls::xml_sheets(page, budget), budget))
    } else if head.contains("<html") || head.contains("<table") {
        Some(crate::workspace::tools::html_text(page))
    } else {
        Some(page.to_owned())
    }
}

thread_local! {
    /// How many files the one being read is inside: archives and messages hold files
    /// that may hold others.
    static NESTING: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Bytes taken out of archives for the file being read, the files inside it
    /// included, each of which opens archives of its own.
    static WORK: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static WORK_LIMIT: std::cell::Cell<u64> = const { std::cell::Cell::new(MAX_WORK) };
}

/// Most bytes reading one file may take out of archives, however they nest or point
/// at the same data: as much as one archive may give.
const MAX_WORK: u64 = 256 << 20;

/// A smaller `MAX_WORK` for the tests on this thread.
#[cfg(test)]
pub(crate) fn limit_work(bytes: u64) {
    WORK_LIMIT.set(bytes);
}

/// Bytes the file being read may still take out of archives.
pub(super) fn work_left() -> u64 {
    if NESTING.get() == 0 {
        return u64::MAX;
    }
    WORK_LIMIT.get().saturating_sub(WORK.get())
}

/// The text of a PDF inside the file being read, which shares its `work_left`.
fn pdf(bytes: &[u8], room: usize) -> Option<String> {
    let allowance = usize::try_from(work_left()).unwrap_or(usize::MAX);
    let (text, taken) = crate::pdf::text_within(bytes, room, allowance);
    spend(taken);
    text.ok()
}

/// Counts bytes taken out of an archive against `work_left`.
pub(super) fn spend(bytes: usize) {
    if NESTING.get() > 0 {
        WORK.set(WORK.get().saturating_add(bytes as u64));
    }
}

/// The text of an Office file, at most `limit` bytes, with a note where it stops.
pub(crate) fn text(kind: Kind, bytes: &[u8], limit: usize) -> Result<String, String> {
    struct Nested(usize);
    impl Drop for Nested {
        fn drop(&mut self) {
            NESTING.set(self.0);
        }
    }
    let depth = NESTING.get();
    if depth == 0 {
        WORK.set(0);
    }
    if depth >= 3
        && matches!(
            kind,
            Kind::Zip | Kind::Tar | Kind::Gzip | Kind::Email | Kind::Outlook
        )
    {
        return Err(t!("文件嵌套太深", "The file is nested too deeply").into());
    }
    NESTING.set(depth + 1);
    let _restore = Nested(depth);
    read(kind, bytes, limit)
}

fn read(kind: Kind, bytes: &[u8], limit: usize) -> Result<String, String> {
    let unreadable = || {
        t!(
            "无法读取这个文件：它可能已损坏或加密",
            "This file cannot be read: it may be damaged or encrypted"
        )
        .to_owned()
    };
    // Reading stops a little past the limit, whatever the file holds: a few kilobytes
    // of XML can repeat one long text in every cell.
    let budget = limit.saturating_add(64 << 10);
    let text = match kind {
        Kind::Rtf => rtf::text(bytes, budget),
        Kind::Doc if bytes.starts_with(b"{\\rtf") => rtf::text(bytes, budget),
        // A Word document renamed `.doc`.
        Kind::Doc if bytes.starts_with(b"PK\x03\x04") => return text(Kind::Word, bytes, limit),
        // Word also saves web pages and plain text under `.doc`.
        Kind::Doc if !compound::compound(bytes) => web_page(bytes, budget),
        Kind::Xls if bytes.starts_with(b"PK\x03\x04") => return text(Kind::Excel, bytes, limit),
        Kind::Xls if !compound::compound(bytes) => web_page(bytes, budget),
        Kind::Xls => match xls::sheets(bytes, budget) {
            Ok(sheets) => Some(workbook(&sheets, budget)),
            Err(xls::Problem::Encrypted) => {
                return Err(t!(
                    "这个 Excel 工作簿有密码保护，无法读取",
                    "This Excel workbook is protected with a password and cannot be read"
                )
                .into());
            }
            Err(xls::Problem::Unreadable) => None,
        },
        Kind::Ppt if bytes.starts_with(b"PK\x03\x04") => {
            return text(Kind::PowerPoint, bytes, limit);
        }
        Kind::Ppt => match ppt::slides(bytes, budget) {
            Ok(slides) => Some(old_slides(&slides, budget)),
            Err(ppt::Problem::Encrypted) => {
                return Err(t!(
                    "这个 PowerPoint 演示文稿有密码保护，无法读取",
                    "This PowerPoint presentation is protected with a password and cannot be read"
                )
                .into());
            }
            Err(ppt::Problem::Unreadable) => None,
        },
        // Saved with a password, Office keeps the file inside the older kind of file;
        // and some sites give older files the newer names.
        Kind::Word | Kind::Excel | Kind::PowerPoint if compound::compound(bytes) => {
            if compound::Compound::open(bytes)
                .is_some_and(|file| file.stream("EncryptionInfo").is_some())
            {
                return Err(t!(
                    "这个 Office 文件有密码保护，无法读取",
                    "This Office file is protected with a password and cannot be read"
                )
                .into());
            }
            let older = match kind {
                Kind::Word => Kind::Doc,
                Kind::Excel => Kind::Xls,
                _ => Kind::Ppt,
            };
            return text(older, bytes, limit);
        }
        Kind::Email => mail::eml(bytes, budget).or_else(|| web_page(bytes, budget)),
        Kind::Outlook => mail::msg(bytes, budget),
        Kind::Zip => bundle::zip(bytes, budget),
        Kind::Tar => bundle::tar(bytes, budget),
        Kind::Gzip => bundle::gzip(bytes, budget),
        Kind::Doc => Some(doc::text(bytes, budget).map_err(|problem| {
            match problem {
                doc::Problem::Encrypted => t!(
                    "这个 Word 文档有密码保护，无法读取",
                    "This Word document is protected with a password and cannot be read"
                )
                .to_owned(),
                doc::Problem::Unreadable => unreadable(),
            }
        })?),
        _ => {
            let archive = Archive::open(bytes).ok_or_else(unreadable)?;
            match kind {
                Kind::Word => word(&archive, budget),
                Kind::Excel => excel(&archive, budget),
                Kind::PowerPoint => slides(&archive, budget),
                Kind::OpenText => open::document(&archive, budget, false),
                Kind::OpenSheet => open::spreadsheet(&archive, budget),
                Kind::OpenSlides => open::document(&archive, budget, true),
                Kind::Epub => open::book(&archive, budget),
                Kind::Rtf
                | Kind::Doc
                | Kind::Xls
                | Kind::Ppt
                | Kind::Email
                | Kind::Outlook
                | Kind::Zip
                | Kind::Tar
                | Kind::Gzip => None,
            }
        }
    }
    .ok_or_else(unreadable)?;
    // Word keeps page breaks, field marks and the like as control characters.
    let text: String = text
        .chars()
        .filter(|&c| !c.is_control() || c == '\n' || c == '\t')
        .collect();
    let text = text.trim();
    if text.is_empty() {
        return Err(t!("文件里没有文字", "The file has no text").into());
    }
    if text.len() <= limit {
        return Ok(text.to_owned());
    }
    let mut cut = limit;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    Ok(format!(
        "{}\n\n[The text stops here; the rest of the file is left out.]",
        &text[..cut]
    ))
}

/// Heading levels by style ID, from the names Word gives its styles ("heading 2",
/// "Title") whatever the language of the document.
fn heading_styles(archive: &Archive) -> HashMap<String, usize> {
    let mut levels = HashMap::new();
    let Some(styles) = archive.text("word/styles.xml") else {
        return levels;
    };
    let mut style = None;
    for token in tokens(&styles) {
        match token {
            Token::Open {
                name, attributes, ..
            } => match local(name) {
                "style" => style = attribute(attributes, "w:styleId").map(String::from),
                "name" => {
                    let value = attribute(attributes, "w:val").unwrap_or_default();
                    let value = value.to_ascii_lowercase();
                    let level = if value == "title" {
                        Some(1)
                    } else {
                        value
                            .strip_prefix("heading ")
                            .and_then(|level| level.parse::<usize>().ok())
                            .map(|level| level.saturating_add(1).min(6))
                    };
                    if let (Some(style), Some(level)) = (&style, level) {
                        levels.insert(style.clone(), level);
                    }
                }
                _ => {}
            },
            Token::Close(name) if local(name) == "style" => style = None,
            _ => {}
        }
    }
    levels
}

fn word(archive: &Archive, budget: usize) -> Option<String> {
    let document = archive.text("word/document.xml")?;
    let headings = heading_styles(archive);
    let mut references = Vec::new();
    let mut out = paragraphs(tokens(&document), &headings, budget, &mut references);
    let shown = diagrams(
        archive,
        "word/document.xml",
        &document,
        budget.saturating_sub(out.len()),
    );
    if !shown.is_empty() {
        out.push_str("\n\n## Diagrams\n");
        out.push_str(&shown);
    }
    if !references.is_empty() {
        let notes = notes(archive, &headings, budget.saturating_sub(out.len()));
        for (title, comments) in [("Notes", false), ("Comments", true)] {
            let listed: Vec<_> = references
                .iter()
                .filter(|(kind, _)| (*kind == "comment") == comments)
                .enumerate()
                .filter_map(|(number, key)| Some((number + 1, notes.get(key)?)))
                .collect();
            if listed.is_empty() {
                continue;
            }
            out.push_str(&format!("\n\n## {title}\n"));
            let mark = if comments { "C" } else { "" };
            for (number, note) in listed {
                out.push_str(&format!("[{mark}{number}] {}\n", note.trim()));
            }
        }
    }
    let lines = margins(archive, &headings, budget.saturating_sub(out.len()));
    if !lines.is_empty() {
        out.push_str("\n\n## Headers and footers\n");
        out.push_str(&lines.join("\n"));
    }
    Some(tidy(&out))
}

/// The lines of a Word document's headers and footers, each once, such as its title,
/// company or confidentiality marking; page numbers are left out.
fn margins(archive: &Archive, headings: &HashMap<String, usize>, budget: usize) -> Vec<String> {
    static PAGE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)^(page|p\.|第)?\s*\d+\s*(页|頁)?\s*((of|/|共)\s*\d+\s*(页|頁)?)?$")
            .expect("valid pattern")
    });
    let mut parts: Vec<String> = relationships(archive, "word/document.xml")
        .into_values()
        .filter(|(kind, _)| kind.ends_with("/header") || kind.ends_with("/footer"))
        .map(|(_, target)| target)
        .collect();
    // Headers before footers, each in its file's order.
    parts.sort_by_key(|part| (part.contains("footer"), part.len(), part.clone()));
    parts.dedup();
    let mut lines: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut used = 0;
    for part in parts {
        let Some(xml) = archive.text(&part) else {
            continue;
        };
        let text = paragraphs(tokens(&xml), headings, budget, &mut Vec::new());
        for line in text.lines().map(str::trim) {
            if line.is_empty() || PAGE.is_match(line) || !seen.insert(line.to_owned()) {
                continue;
            }
            used += line.len() + 1;
            if used > budget {
                return lines;
            }
            lines.push(line.to_owned());
        }
    }
    lines
}

/// The footnotes, endnotes and comments of a Word document by part and ID, such as
/// `("footnote", "2")`; each comment starts with its author's name.
fn notes(
    archive: &Archive,
    headings: &HashMap<String, usize>,
    budget: usize,
) -> HashMap<(&'static str, String), String> {
    let mut notes = HashMap::new();
    let mut used = 0;
    for kind in ["footnote", "endnote", "comment"] {
        let Some(xml) = archive.text(&format!("word/{kind}s.xml")) else {
            continue;
        };
        let mut note: Option<(String, String, Vec<Token>)> = None;
        for token in tokens(&xml) {
            match &token {
                Token::Open {
                    name,
                    attributes,
                    empty: false,
                } if local(name) == kind => {
                    let id = attribute(attributes, "w:id").unwrap_or_default();
                    let author = attribute(attributes, "w:author").unwrap_or_default();
                    note = Some((id.into_owned(), author.into_owned(), Vec::new()));
                    continue;
                }
                Token::Close(name) if local(name) == kind => {
                    if let Some((id, author, inner)) = note.take() {
                        let text =
                            paragraphs(inner.into_iter(), headings, budget - used, &mut Vec::new());
                        used = (used + text.len()).min(budget);
                        let mut text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                        if !author.is_empty() {
                            text = format!("{author}: {text}");
                        }
                        notes.insert((kind, id), text);
                    }
                    continue;
                }
                _ => {}
            }
            // A real note is a few hundred tokens; one left open to the end of a large
            // part would otherwise hold every token after it at once.
            if let Some((.., inner)) = &mut note
                && inner.len() < MAX_NOTE_TOKENS
            {
                inner.push(token);
            }
        }
    }
    notes
}

/// Tokens of one footnote, endnote or comment kept to be read once it closes.
const MAX_NOTE_TOKENS: usize = 200_000;

/// The text of Word paragraphs and tables, with Markdown-like headings, lists and
/// tables; footnote and endnote references become `[1]` and comments `[C1]`, numbered
/// in order through `references`.
fn paragraphs<'a>(
    tokens: impl Iterator<Item = Token<'a>>,
    headings: &HashMap<String, usize>,
    budget: usize,
    references: &mut Vec<(&'static str, String)>,
) -> String {
    let mut out = String::new();
    let (mut run, mut text) = (false, false);
    let mut cells = 0usize;
    // Notes and comments are numbered on from those earlier parts referred to.
    let mut comments = references
        .iter()
        .filter(|(kind, _)| *kind == "comment")
        .count();
    let mut notes = references.len() - comments;
    // Word writes each text box twice, as DrawingML and as a VML fallback for old
    // readers; only the first is read.
    let mut fallback = 0usize;
    // Text moved with changes tracked stays where it was too, as runs that read as any
    // other; only where it went is read.
    let mut moved = 0usize;
    for token in tokens {
        match &token {
            Token::Open { name, empty, .. } if local(name) == "Fallback" => {
                fallback += usize::from(!empty);
                continue;
            }
            Token::Close(name) if local(name) == "Fallback" => {
                fallback = fallback.saturating_sub(1);
                continue;
            }
            Token::Open { name, empty, .. } if local(name) == "moveFrom" => {
                moved += usize::from(!empty);
                continue;
            }
            Token::Close(name) if local(name) == "moveFrom" => {
                moved = moved.saturating_sub(1);
                continue;
            }
            _ if fallback > 0 || moved > 0 => continue,
            _ => {}
        }
        match token {
            Token::Open {
                name,
                attributes,
                empty,
            } => match local(name) {
                "r" => run = !empty,
                "t" if !empty => text = true,
                // Tabs and breaks in runs; a paragraph's tab stops are `tab` too.
                "tab" if run => out.push('\t'),
                "br" | "cr" if run => out.push(if cells > 0 { ' ' } else { '\n' }),
                "pStyle" if cells == 0 => {
                    let style = attribute(attributes, "w:val").unwrap_or_default();
                    if let Some(&level) = headings.get(style.as_ref()) {
                        out.push_str(&"#".repeat(level));
                        out.push(' ');
                    }
                }
                "numPr" if cells == 0 && !out.ends_with("# ") && !out.ends_with("- ") => {
                    out.push_str("- ");
                }
                "footnoteReference" | "endnoteReference" => {
                    let kind = if local(name) == "footnoteReference" {
                        "footnote"
                    } else {
                        "endnote"
                    };
                    let id = attribute(attributes, "w:id").unwrap_or_default();
                    references.push((kind, id.into_owned()));
                    notes += 1;
                    out.push_str(&format!("[{notes}]"));
                }
                "commentReference" => {
                    let id = attribute(attributes, "w:id").unwrap_or_default();
                    references.push(("comment", id.into_owned()));
                    comments += 1;
                    out.push_str(&format!("[C{comments}]"));
                }
                "tr" => out.push('|'),
                "tc" => {
                    cells += 1;
                    out.push(' ');
                }
                _ => {}
            },
            Token::Close(name) => match local(name) {
                "r" => run = false,
                "t" => text = false,
                "p" => out.push(if cells > 0 { ' ' } else { '\n' }),
                "tc" => {
                    cells = cells.saturating_sub(1);
                    trim_spaces(&mut out);
                    out.push_str(" |");
                }
                "tr" => out.push('\n'),
                "tbl" => out.push('\n'),
                _ => {}
            },
            Token::Text(content) if text => {
                out.push_str(&unescape(content));
                if out.len() > budget {
                    break;
                }
            }
            Token::Text(_) => {}
        }
    }
    out
}

fn trim_spaces(out: &mut String) {
    let kept = out.trim_end_matches([' ', '\t']).len();
    out.truncate(kept);
}

/// Lines without trailing spaces, and at most one blank line in a row.
fn tidy(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut blank = false;
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            if !blank && !out.is_empty() {
                out.push('\n');
            }
            blank = true;
            continue;
        }
        blank = false;
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// The text of shared strings, by index, leaving out phonetic guides.
fn shared_strings(archive: &Archive, budget: usize) -> Vec<String> {
    let mut strings = Vec::new();
    let mut held = 0;
    let Some(xml) = archive.text("xl/sharedStrings.xml") else {
        return strings;
    };
    let mut current = String::new();
    let (mut text, mut phonetic) = (false, false);
    for token in tokens(&xml) {
        match token {
            Token::Open { name, empty, .. } => match local(name) {
                // An empty item still holds its place: later cells name strings by it.
                // Each item counts as a few bytes, so a file of empty ones ends too.
                "si" if empty => {
                    held += 8;
                    strings.push(String::new());
                    if held > budget {
                        break;
                    }
                }
                "si" => {
                    held += 8;
                    current.clear();
                }
                "t" if !empty => text = true,
                "rPh" => phonetic = !empty,
                _ => {}
            },
            Token::Close(name) => match local(name) {
                "si" => strings.push(excel_text(&std::mem::take(&mut current)).into_owned()),
                "t" => text = false,
                "rPh" => phonetic = false,
                _ => {}
            },
            Token::Text(content) if text && !phonetic => {
                let content = unescape(content);
                held += content.len();
                current.push_str(&content);
                if held > budget {
                    strings.push(std::mem::take(&mut current));
                    break;
                }
            }
            Token::Text(_) => {}
        }
    }
    strings
}

/// The sheets in workbook order, each with its name and the entry holding it.
fn sheets(archive: &Archive) -> Vec<(String, String)> {
    let targets = relationships(archive, "xl/workbook.xml");
    let mut sheets = Vec::new();
    if let Some(workbook) = archive.text("xl/workbook.xml") {
        for token in tokens(&workbook) {
            if let Token::Open {
                name, attributes, ..
            } = token
                && local(name) == "sheet"
                && let Some(id) = attribute(attributes, "r:id")
                && let Some((_, target)) = targets.get(id.as_ref())
            {
                let name = attribute(attributes, "name").unwrap_or_default();
                sheets.push((name.into_owned(), target.clone()));
            }
        }
    }
    if sheets.is_empty() {
        let mut names: Vec<_> = archive
            .names()
            .filter(|name| name.starts_with("xl/worksheets/") && name.ends_with(".xml"))
            .map(String::from)
            .collect();
        names.sort_by_key(|name| number_in(name));
        sheets = names
            .into_iter()
            .enumerate()
            .map(|(index, name)| (format!("Sheet{}", index + 1), name))
            .collect();
    }
    sheets
}

fn number_in(name: &str) -> u32 {
    let digits: String = name.chars().filter(char::is_ascii_digit).collect();
    digits.parse().unwrap_or(u32::MAX)
}

/// The zero-based column of a cell reference such as `AB12`.
fn column(reference: &str) -> Option<usize> {
    let letters = reference
        .bytes()
        .take_while(u8::is_ascii_alphabetic)
        .collect::<Vec<_>>();
    if letters.is_empty() || letters.len() > 3 {
        return None;
    }
    let number = letters.iter().fold(0usize, |number, letter| {
        number * 26 + usize::from(letter.to_ascii_uppercase() - b'A') + 1
    });
    Some(number - 1)
}

fn column_name(mut index: usize) -> String {
    let mut name = Vec::new();
    loop {
        name.push(b'A' + (index % 26) as u8);
        if index < 26 {
            break;
        }
        index = index / 26 - 1;
    }
    name.reverse();
    String::from_utf8(name).unwrap_or_default()
}

fn csv(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

/// Columns a sheet has at most, as in Excel (A to XFD); the empty cells a row is
/// padded with count against the budget like the text.
const MAX_COLUMNS: usize = 16_384;

fn excel(archive: &Archive, budget: usize) -> Option<String> {
    // Excel keeps strings in the order they were first typed over the file's life, so
    // the first rows can name the last of them: they are read past the budget, as the
    // `.xls` reader reads them.
    let strings = shared_strings(archive, budget.saturating_add(64 << 20));
    let dates = dates::Dates::load(archive);
    let sheets = sheets(archive);
    if sheets.is_empty() {
        return None;
    }
    let mut out = String::new();
    for (name, entry) in sheets {
        if out.len() > budget {
            break;
        }
        let Some(xml) = archive.text(&entry) else {
            continue;
        };
        // What the rows read so far hold, counted as they are read: a cell can repeat
        // a long shared string any number of times.
        let mut held = out.len();
        let mut rows: Rows = Vec::new();
        let mut row = (String::new(), Vec::<String>::new());
        // Where a cell goes, its type and its style.
        let mut cell: Option<(Option<usize>, String, Option<usize>)> = None;
        let mut value = String::new();
        let (mut reading, mut phonetic) = (false, false);
        for token in tokens(&xml) {
            match token {
                Token::Open {
                    name,
                    attributes,
                    empty,
                } => match local(name) {
                    "row" => {
                        let number = attribute(attributes, "r").unwrap_or_default();
                        row = (number.into_owned(), Vec::new());
                    }
                    "c" => {
                        let reference = attribute(attributes, "r").unwrap_or_default();
                        let kind = attribute(attributes, "t").unwrap_or_default();
                        let style = attribute(attributes, "s")
                            .and_then(|style| style.trim().parse::<usize>().ok());
                        value.clear();
                        cell = (!empty).then(|| (column(&reference), kind.into_owned(), style));
                    }
                    "v" | "t" if !empty && cell.is_some() => reading = true,
                    "rPh" => phonetic = !empty,
                    _ => {}
                },
                Token::Close(name) => match local(name) {
                    "v" | "t" => reading = false,
                    "rPh" => phonetic = false,
                    "c" => {
                        let Some((place, kind, style)) = cell.take() else {
                            continue;
                        };
                        let shown = match kind.as_str() {
                            "s" => value
                                .trim()
                                .parse::<usize>()
                                .ok()
                                .and_then(|index| strings.get(index))
                                .cloned()
                                .unwrap_or_default(),
                            "b" => if value.trim() == "1" { "TRUE" } else { "FALSE" }.into(),
                            "" | "n" => {
                                let number = std::mem::take(&mut value);
                                match dates.show(style, &number) {
                                    Some(shown) => shown,
                                    None => general(number),
                                }
                            }
                            _ => excel_text(&std::mem::take(&mut value)).into_owned(),
                        };
                        let place = place.unwrap_or(row.1.len());
                        held += shown.len() + 1;
                        if place < MAX_COLUMNS {
                            if row.1.len() <= place {
                                // The empty cells before it are written out too, a
                                // comma each.
                                held += place - row.1.len();
                                row.1.resize(place + 1, String::new());
                            }
                            row.1[place] = shown;
                        }
                        if held > budget {
                            rows.push(std::mem::take(&mut row));
                            break;
                        }
                    }
                    "row" => {
                        while row.1.last().is_some_and(String::is_empty) {
                            row.1.pop();
                        }
                        if !row.1.is_empty() {
                            rows.push(std::mem::take(&mut row));
                        }
                    }
                    _ => {}
                },
                Token::Text(content) if reading && !phonetic => value.push_str(&unescape(content)),
                Token::Text(_) => {}
            }
        }
        write_sheet(&mut out, &name, &rows, budget);
    }
    Some(out)
}

/// A sheet's rows, each with its number as Excel shows it and its cells from column A.
type Rows = Vec<(String, Vec<String>)>;

/// A sheet as comma-separated rows under a line naming its columns.
fn write_sheet(out: &mut String, name: &str, rows: &Rows, budget: usize) {
    out.push_str(&format!("## Sheet: {name}\n"));
    let width = rows.iter().map(|(_, cells)| cells.len()).max().unwrap_or(0);
    if width == 0 {
        out.push_str("(empty)\n\n");
        return;
    }
    let header: Vec<String> = (0..width).map(column_name).collect();
    out.push_str(&format!("Row,{}\n", header.join(",")));
    for (index, (number, cells)) in rows.iter().enumerate() {
        let number = if number.is_empty() {
            (index + 1).to_string()
        } else {
            number.clone()
        };
        let cells: Vec<String> = cells.iter().map(|value| csv(value)).collect();
        out.push_str(&format!("{number},{}\n", cells.join(",")));
        if out.len() > budget {
            break;
        }
    }
    out.push('\n');
}

/// Slides of a PowerPoint 97–2003 presentation, written as those of newer ones are.
fn old_slides(slides: &[(bool, String, String)], budget: usize) -> String {
    let mut out = String::new();
    for (index, (hidden, text, notes)) in slides.iter().enumerate() {
        if out.len() > budget {
            break;
        }
        out.push_str(&format!("## Slide {}", index + 1));
        out.push_str(if *hidden { " (hidden)\n" } else { "\n" });
        let text = tidy(text);
        if !text.trim().is_empty() {
            out.push_str(text.trim_end());
            out.push('\n');
        }
        let notes = tidy(notes);
        if !notes.trim().is_empty() {
            out.push_str("Notes:\n");
            out.push_str(notes.trim_end());
            out.push('\n');
        }
        out.push('\n');
    }
    out
}

/// Sheets, one after another.
fn workbook(sheets: &[(String, Rows)], budget: usize) -> String {
    let mut out = String::new();
    for (name, rows) in sheets {
        if out.len() > budget {
            break;
        }
        write_sheet(&mut out, name, rows, budget);
    }
    out
}

fn slides(archive: &Archive, budget: usize) -> Option<String> {
    let names = slide_names(archive);
    if names.is_empty() {
        return None;
    }
    let mut out = String::new();
    for (index, name) in names.iter().enumerate() {
        if out.len() > budget {
            break;
        }
        let Some(xml) = archive.text(name) else {
            out.push_str(&format!("## Slide {}\n\n", index + 1));
            continue;
        };
        // A slide left out of the slide show says so.
        let hidden = tokens(&xml).find_map(|token| match token {
            Token::Open {
                name, attributes, ..
            } if local(name) == "sld" => {
                Some(attribute(attributes, "show").as_deref() == Some("0"))
            }
            _ => None,
        });
        out.push_str(&format!("## Slide {}", index + 1));
        out.push_str(if hidden == Some(true) {
            " (hidden)\n"
        } else {
            "\n"
        });
        let slide = tidy(&drawing_text(&xml, false, budget.saturating_sub(out.len())));
        if !slide.trim().is_empty() {
            out.push_str(slide.trim_end());
            out.push('\n');
        }
        out.push_str(&diagrams(
            archive,
            name,
            &xml,
            budget.saturating_sub(out.len()),
        ));
        let notes = relationships(archive, name)
            .into_values()
            .find(|(kind, _)| kind.ends_with("/notesSlide"))
            .and_then(|(_, notes)| archive.text(&notes))
            .map(|xml| tidy(&drawing_text(&xml, true, budget.saturating_sub(out.len()))))
            .filter(|notes| !notes.trim().is_empty());
        if let Some(notes) = notes {
            out.push_str("Notes:\n");
            out.push_str(notes.trim_end());
            out.push('\n');
        }
        out.push('\n');
    }
    Some(out)
}

/// The slides of a presentation in the order they are shown, as entry names: by the
/// presentation's own list, or by the numbers in their names where it has none.
fn slide_names(archive: &Archive) -> Vec<String> {
    let targets = relationships(archive, "ppt/presentation.xml");
    let mut names: Vec<String> = Vec::new();
    let mut listed = std::collections::HashSet::new();
    if let Some(presentation) = archive.text("ppt/presentation.xml") {
        for token in tokens(&presentation) {
            if let Token::Open {
                name, attributes, ..
            } = token
                && local(name) == "sldId"
                && let Some(id) = attribute(attributes, "r:id")
                && let Some((_, target)) = targets.get(id.as_ref())
                && archive.contains(target)
                && listed.insert(target.clone())
            {
                names.push(target.clone());
            }
        }
    }
    if names.is_empty() {
        names = archive
            .names()
            .filter(|name| {
                name.strip_prefix("ppt/slides/slide")
                    .and_then(|rest| rest.strip_suffix(".xml"))
                    .is_some_and(|number| number.bytes().all(|b| b.is_ascii_digit()))
            })
            .map(String::from)
            .collect();
        names.sort_by_key(|name| number_in(name));
    }
    names
}

/// The text of a slide's shapes, a paragraph to a line; with `notes`, only that of the
/// notes placeholder, leaving out the slide number and header and footer fields.
fn drawing_text(xml: &str, notes: bool, budget: usize) -> String {
    let mut out = String::new();
    let mut shape = String::new();
    let (mut text, mut body) = (false, !notes);
    for token in tokens(xml) {
        match token {
            Token::Open {
                name,
                attributes,
                empty,
            } => match local(name) {
                "t" => text = !empty,
                // `a:t` holds only text; SmartArt's `dgm:t` holds paragraphs.
                _ if text => text = false,
                "br" => shape.push('\n'),
                "ph" if notes => {
                    body = attribute(attributes, "type").as_deref() == Some("body");
                }
                _ => {}
            },
            Token::Close(name) => match local(name) {
                "t" => text = false,
                "p" => shape.push('\n'),
                "sp" => {
                    if body {
                        out.push_str(&shape);
                    }
                    shape.clear();
                    body = !notes;
                }
                _ => {}
            },
            Token::Text(content) if text => {
                shape.push_str(&unescape(content));
                if out.len() + shape.len() > budget {
                    break;
                }
            }
            Token::Text(_) => {}
        }
    }
    if body {
        out.push_str(&shape);
    }
    out
}

/// The text of the SmartArt diagrams in `xml`, the part `part`, in the order it holds
/// them, a line to a shape: from the drawing Office keeps of each, as it is shown, or
/// from the diagram's data where there is none.
fn diagrams(archive: &Archive, part: &str, xml: &str, budget: usize) -> String {
    let mut out = String::new();
    if !xml.contains("relIds") {
        return out;
    }
    let targets = relationships(archive, part);
    let mut seen = std::collections::HashSet::new();
    for token in tokens(xml) {
        let Token::Open {
            name, attributes, ..
        } = token
        else {
            continue;
        };
        let Some((_, data)) = (local(name) == "relIds")
            .then(|| attribute(attributes, "r:dm"))
            .flatten()
            .and_then(|id| targets.get(id.as_ref()))
        else {
            continue;
        };
        if out.len() > budget || !seen.insert(data.clone()) {
            continue;
        }
        let Some(model) = archive.text(data) else {
            continue;
        };
        // The data names its drawing by a relationship of the part that shows it.
        let drawing = tokens(&model)
            .find_map(|token| match token {
                Token::Open {
                    name, attributes, ..
                } if local(name) == "dataModelExt" => attribute(attributes, "relId"),
                _ => None,
            })
            .and_then(|id| targets.get(id.as_ref()))
            .and_then(|(_, drawing)| archive.text(drawing));
        let text = drawing_text(
            drawing.as_deref().unwrap_or(&model),
            false,
            budget.saturating_sub(out.len()),
        );
        for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// The relationships of the part `part`, by ID: each one's type and the entry it
/// points to.
fn relationships(archive: &Archive, part: &str) -> HashMap<String, (String, String)> {
    let (folder, file) = part.rsplit_once('/').unwrap_or(("", part));
    let mut targets = HashMap::new();
    let Some(xml) = archive.text(&format!("{folder}/_rels/{file}.rels")) else {
        return targets;
    };
    for token in tokens(&xml) {
        if let Token::Open {
            name, attributes, ..
        } = token
            && local(name) == "Relationship"
            && let (Some(id), Some(target)) =
                (attribute(attributes, "Id"), attribute(attributes, "Target"))
        {
            let kind = attribute(attributes, "Type").unwrap_or_default();
            targets.insert(id.into_owned(), (kind.into_owned(), entry(folder, &target)));
        }
    }
    targets
}

/// The entry a relationship's target names, from the folder of the part it is in.
fn entry(folder: &str, target: &str) -> String {
    let mut parts: Vec<&str> = match target.strip_prefix('/') {
        Some(_) => Vec::new(),
        None => folder.split('/').filter(|part| !part.is_empty()).collect(),
    };
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    parts.join("/")
}
