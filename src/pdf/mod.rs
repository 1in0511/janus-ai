//! The text of a PDF, for services that cannot read PDFs themselves.
//!
//! Enough for the text layer most PDFs have. Objects are found by scanning the file,
//! so a damaged cross-reference table does not matter, and objects packed in object
//! streams are read too. Text comes from each font's ToUnicode map, the predefined
//! Unicode CMaps or a simple font's encoding, and lines and spaces from where the
//! glyphs sit. Files that need a password to open are refused; scanned pages have no text to give.
use janus::core::Lock;

mod content;
mod crypt;
mod document;
mod fonts;
mod objects;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Problem {
    NotPdf,
    Encrypted,
    /// No page has a text layer, as with a scan.
    NoText,
    /// The pages draw text, but only with fonts that do not say which characters
    /// their codes stand for.
    Unmapped,
}

/// How many pages the PDF has, if it can be read.
pub(crate) fn page_count(data: &[u8]) -> Option<usize> {
    summary(data)
        .map(|(pages, _)| pages)
        .filter(|&pages| pages > 0)
}

/// Whether the PDF is encrypted, even if it opens without a password, as files
/// restricted against copying or printing are; some services refuse such files.
pub(crate) fn protected(data: &[u8]) -> bool {
    summary(data).is_some_and(|(_, protected)| protected)
}

/// A PDF's page count and whether it is encrypted, if it can be read.
fn summary(data: &[u8]) -> Option<(usize, bool)> {
    use std::{
        collections::HashMap,
        hash::{Hash, Hasher},
        sync::{Mutex, OnceLock},
    };
    /// Page count and encryption by a hash of the file.
    type Summaries = HashMap<u64, Option<(usize, bool)>>;
    static PAGES: OnceLock<Mutex<Summaries>> = OnceLock::new();
    let head = &data[..data.len().min(1024)];
    if !head.windows(5).any(|window| window == b"%PDF-") {
        return None;
    }
    // A chat sends its PDFs with every request: each is counted once, told from the
    // others by its length and three samples.
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    data.len().hash(&mut hasher);
    for at in [0, data.len() / 2, data.len().saturating_sub(4096)] {
        data[at..(at + 4096).min(data.len())].hash(&mut hasher);
    }
    let key = hasher.finish();
    let cache = PAGES.get_or_init(Default::default);
    if let Some(pages) = cache.locked().get(&key) {
        return *pages;
    }
    let document = document::Document::parse(data);
    let pages = Some((document.pages().len(), document.protected()));
    let mut cache = cache.locked();
    if cache.len() >= 256 {
        cache.clear();
    }
    cache.insert(key, pages);
    pages
}

/// What a model is taken to read on each page of a PDF sent as it is: services send it
/// the page's text and a picture of it, which comes to 1,500 to 3,000 tokens.
pub(crate) const PAGE_TOKENS: usize = 2_500;

/// The text of each page in order, marked `[Page n]` when there are several. Text past
/// `limit` bytes is left out, with a note saying where it stops.
pub(crate) fn text(data: &[u8], limit: usize) -> Result<String, Problem> {
    text_within(data, limit, usize::MAX).0
}

/// [`text`] of a PDF inside another file, as an e-mail's attachment or an archive's
/// entry: the streams it decodes and the content it reads are each held to
/// `allowance` bytes, so many of them share what the outer file may take. Returns too
/// the bytes it took, the file's own included.
pub(crate) fn text_within(
    data: &[u8],
    limit: usize,
    allowance: usize,
) -> (Result<String, Problem>, usize) {
    let head = &data[..data.len().min(1024)];
    if !head.windows(5).any(|window| window == b"%PDF-") {
        return (Err(Problem::NotPdf), 0);
    }
    let document = document::Document::parse_within(data, allowance);
    let mut reader = content::Reader::new(&document).within(allowance);
    let text = pages_text(&document, &mut reader, limit);
    let taken = data
        .len()
        .saturating_add(document.decoded())
        .saturating_add(reader.read());
    (text, taken)
}

fn pages_text(
    document: &document::Document,
    reader: &mut content::Reader,
    limit: usize,
) -> Result<String, Problem> {
    if document.encrypted() {
        return Err(Problem::Encrypted);
    }
    let pages = document.pages();
    let mut out = String::new();
    let mut found = false;
    let missing = |reader: &content::Reader| {
        if reader.unmapped > 0 {
            Problem::Unmapped
        } else {
            Problem::NoText
        }
    };
    let mut cut_short = false;
    for (index, page) in pages.iter().enumerate() {
        let before = reader.unmapped;
        let text = reader.page(page, limit.saturating_sub(out.len()).saturating_add(64));
        found |= !text.is_empty();
        let mut piece = String::new();
        if pages.len() > 1 {
            piece.push_str(&format!("[Page {}]\n", index + 1));
        }
        piece.push_str(match (text.is_empty(), reader.unmapped > before) {
            (false, _) => &text,
            (true, _) if reader.stopped => "(not read)",
            (true, true) => "(the text on this page uses fonts that cannot be decoded)",
            (true, false) => "(no text on this page)",
        });
        piece.push_str("\n\n");
        if out.len() + piece.len() > limit {
            let mut cut = limit.saturating_sub(out.len()).min(piece.len());
            while !piece.is_char_boundary(cut) {
                cut -= 1;
            }
            out.push_str(&piece[..cut]);
            out.push_str(&format!(
                "\n\n[The text stops here, on page {} of {}; the rest of the PDF is left out.]",
                index + 1,
                pages.len()
            ));
            return if found { Ok(out) } else { Err(missing(reader)) };
        }
        out.push_str(&piece);
        // The pages after it would each read as having no text.
        if reader.stopped && index + 1 < pages.len() {
            cut_short = true;
            out.push_str(&format!(
                "[The pages draw more than Janus reads from one file, so it stopped on page {} of {}; the rest of the PDF is left out.]\n\n",
                index + 1,
                pages.len()
            ));
            break;
        }
    }
    // What was typed into a form is not drawn on its pages until a viewer draws it.
    let fields = document.form_fields();
    if !fields.is_empty() {
        let mut piece = String::from("[Form fields]\n");
        for (name, value) in fields {
            piece.push_str(&format!("{name}: {value}\n"));
        }
        let mut cut = limit.saturating_sub(out.len()).min(piece.len());
        while !piece.is_char_boundary(cut) {
            cut -= 1;
        }
        out.push_str(&piece[..cut]);
        found = true;
    }
    if !found {
        return Err(missing(reader));
    }
    let mut out = out.trim_end().to_owned();
    let shown = out.chars().filter(|c| !c.is_whitespace()).count();
    if reader.unmapped > 20 && reader.unmapped * 10 > shown {
        out.push_str(&format!(
            "\n\n[About {} characters are drawn with fonts that do not say which characters they are, so they are left out; a picture of the page shows them.]",
            reader.unmapped
        ));
    }
    if document.spent() && !cut_short {
        out.push_str("\n\n[The PDF holds more than Janus decodes from one file; some text near the end may be missing.]");
    }
    Ok(out)
}
