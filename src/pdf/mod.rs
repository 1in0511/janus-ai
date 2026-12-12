//! The text of a PDF, for services that cannot read PDFs themselves.
//!
//! Enough for the text layer most PDFs have. Objects are found by scanning the file,
//! so a damaged cross-reference table does not matter, and objects packed in object
//! streams are read too. Text comes from each font's ToUnicode map, the predefined
//! Unicode CMaps or a simple font's encoding, and lines and spaces from where the
//! glyphs sit. Encrypted files are refused; scanned pages have no text to give.

mod content;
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
}

/// How many pages the PDF has, if it can be read.
pub(crate) fn page_count(data: &[u8]) -> Option<usize> {
    let head = &data[..data.len().min(1024)];
    if !head.windows(5).any(|window| window == b"%PDF-") {
        return None;
    }
    let pages = document::Document::parse(data).pages().len();
    (pages > 0).then_some(pages)
}

/// The text of each page in order, marked `[Page n]` when there are several. Text past
/// `limit` bytes is left out, with a note saying where it stops.
pub(crate) fn text(data: &[u8], limit: usize) -> Result<String, Problem> {
    let head = &data[..data.len().min(1024)];
    if !head.windows(5).any(|window| window == b"%PDF-") {
        return Err(Problem::NotPdf);
    }
    let document = document::Document::parse(data);
    if document.encrypted() {
        return Err(Problem::Encrypted);
    }
    let pages = document.pages();
    let mut reader = content::Reader::new(&document);
    let mut out = String::new();
    let mut found = false;
    for (index, page) in pages.iter().enumerate() {
        let text = reader.page(page, limit.saturating_sub(out.len()).saturating_add(64));
        found |= !text.is_empty();
        let mut piece = String::new();
        if pages.len() > 1 {
            piece.push_str(&format!("[Page {}]\n", index + 1));
        }
        piece.push_str(if text.is_empty() {
            "(no text on this page)"
        } else {
            &text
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
            return if found { Ok(out) } else { Err(Problem::NoText) };
        }
        out.push_str(&piece);
    }
    if !found {
        return Err(Problem::NoText);
    }
    Ok(out.trim_end().to_owned())
}
