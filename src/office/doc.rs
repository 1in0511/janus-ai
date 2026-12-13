//! The text of Word 97–2003 documents (`.doc`), as Word and WPS still save them: the
//! compound file's `WordDocument` stream, read in the order its piece table gives.

use super::compound::{Compound, u16_at, u32_at};

/// Why a `.doc` file gives no text.
pub(super) enum Problem {
    Unreadable,
    Encrypted,
}

/// The text of a Word 97–2003 document's body, at most about `budget` bytes, a
/// paragraph to a line and table cells separated by ` | `.
pub(super) fn text(data: &[u8], budget: usize) -> Result<String, Problem> {
    let file = Compound::open(data).ok_or(Problem::Unreadable)?;
    let word = file.stream("WordDocument").ok_or(Problem::Unreadable)?;
    if u16_at(&word, 0) != Some(0xa5ec) {
        return Err(Problem::Unreadable);
    }
    let flags = u16_at(&word, 0x0a).ok_or(Problem::Unreadable)?;
    // fEncrypted; fObfuscated only says how, when it is set.
    if flags & 0x0100 != 0 {
        return Err(Problem::Encrypted);
    }
    let table = file
        .stream(if flags & 0x0200 != 0 {
            "1Table"
        } else {
            "0Table"
        })
        .ok_or(Problem::Unreadable)?;
    // The FIB: its 16-bit words, then its 32-bit ones, which hold the body's length,
    // then the places of the other structures, the piece table's among them.
    let words = usize::from(u16_at(&word, 0x20).ok_or(Problem::Unreadable)?);
    let longs_at = 0x22 + words * 2;
    let longs = usize::from(u16_at(&word, longs_at).ok_or(Problem::Unreadable)?);
    let body = u32_at(&word, longs_at + 2 + 3 * 4).ok_or(Problem::Unreadable)? as usize;
    let place_count =
        usize::from(u16_at(&word, longs_at + 2 + longs * 4).ok_or(Problem::Unreadable)?);
    let places = longs_at + 2 + longs * 4 + 2;
    if place_count <= 33 {
        return Err(Problem::Unreadable);
    }
    let clx_at = u32_at(&word, places + 33 * 8).ok_or(Problem::Unreadable)? as usize;
    let clx_size = u32_at(&word, places + 33 * 8 + 4).ok_or(Problem::Unreadable)? as usize;
    let clx = table
        .get(clx_at..clx_at.saturating_add(clx_size))
        .ok_or(Problem::Unreadable)?;
    // Formatting comes first, then the table of pieces.
    let mut at = 0;
    while clx.get(at) == Some(&1) {
        at += 3 + usize::from(u16_at(clx, at + 1).ok_or(Problem::Unreadable)?);
    }
    if clx.get(at) != Some(&2) {
        return Err(Problem::Unreadable);
    }
    let size = u32_at(clx, at + 1).ok_or(Problem::Unreadable)? as usize;
    let pieces = clx.get(at + 5..at + 5 + size).ok_or(Problem::Unreadable)?;
    // n + 1 character positions, then n descriptors of 8 bytes.
    let count = pieces.len().saturating_sub(4) / 12;
    let row_ends = row_ends(&word, &table, places);
    // A cell mark that ends a row, told from the others by where it is in the stream.
    let mark = |at: usize, c: char| match &row_ends {
        Some(ends) if c == '\u{7}' && ends.ends(at) => ROW_END,
        _ => c,
    };
    let mut out = String::new();
    let mut taken = 0usize;
    for index in 0..count {
        if taken >= body || out.len() > budget {
            break;
        }
        let start = u32_at(pieces, index * 4).unwrap_or(0) as usize;
        let end = u32_at(pieces, index * 4 + 4).unwrap_or(0) as usize;
        let characters = end.saturating_sub(start).min(body - taken);
        let descriptor = (count + 1) * 4 + index * 8;
        let Some(place) = u32_at(pieces, descriptor + 2) else {
            break;
        };
        let compressed = place & 0x4000_0000 != 0;
        if compressed {
            let from = (place & 0x3fff_ffff) as usize / 2;
            let bytes = word
                .get(from..from.saturating_add(characters))
                .unwrap_or_default();
            let text = crate::platform::encoding::decode_labeled(bytes, "cp1252")
                .unwrap_or_else(|| bytes.iter().map(|&byte| byte as char).collect());
            // One byte a character, so a cell mark's place is its index.
            if text.chars().count() == bytes.len() {
                out.extend(
                    text.chars()
                        .enumerate()
                        .map(|(index, c)| mark(from + index, c)),
                );
            } else {
                out.push_str(&text);
            }
        } else {
            let from = place as usize;
            let bytes = word
                .get(from..from.saturating_add(characters.saturating_mul(2)))
                .unwrap_or_default();
            let mut units = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .enumerate()
                .map(|(index, unit)| (from + index * 2, u16::from_le_bytes(*unit)));
            let mut pending = None;
            for (at, unit) in units.by_ref() {
                match (pending.take(), unit) {
                    (Some(high), 0xdc00..=0xdfff) => {
                        out.extend(char::decode_utf16([high, unit]).flatten())
                    }
                    (high, 0xd800..=0xdbff) => {
                        if high.is_some() {
                            out.push('\u{fffd}');
                        }
                        pending = Some(unit);
                    }
                    (high, unit) => {
                        if high.is_some() {
                            out.push('\u{fffd}');
                        }
                        let c = char::from_u32(u32::from(unit)).unwrap_or('\u{fffd}');
                        out.push(mark(at, c));
                    }
                }
            }
            if pending.is_some() {
                out.push('\u{fffd}');
            }
        }
        taken += characters;
    }
    Ok(super::tidy(&clean(&out, row_ends.is_some())))
}

/// Stands for a cell mark that ends a table row: a noncharacter, which text never holds.
const ROW_END: char = '\u{fdd0}';

/// The places in the `WordDocument` stream of paragraphs that end table rows, sorted.
struct RowEnds(Vec<(usize, usize)>);

impl RowEnds {
    fn ends(&self, at: usize) -> bool {
        let index = self.0.partition_point(|&(start, _)| start <= at);
        index > 0 && at < self.0[index - 1].1
    }
}

/// Where the paragraphs that end table rows are, from the paragraph properties: the
/// table of formatting pages, each page's runs of paragraphs, and each run's properties,
/// which say `sprmPFTtp` (or `sprmPFInnerTtp` in a nested table) for a row's end.
fn row_ends(word: &[u8], table: &[u8], places: usize) -> Option<RowEnds> {
    let at = u32_at(word, places + 13 * 8)? as usize;
    let size = u32_at(word, places + 13 * 8 + 4)? as usize;
    let plc = table.get(at..at.checked_add(size)?)?;
    let count = plc.len().checked_sub(4)? / 8;
    let mut ends = Vec::new();
    let mut pages = std::collections::HashSet::new();
    for index in 0..count {
        let page = (u32_at(plc, (count + 1) * 4 + index * 4)? & 0x003f_ffff) as usize;
        if !pages.insert(page) {
            continue;
        }
        let Some(page) = word.get(page * 512..page * 512 + 512) else {
            continue;
        };
        let runs = usize::from(page[511]);
        for run in 0..runs {
            let (Some(start), Some(end)) = (u32_at(page, run * 4), u32_at(page, run * 4 + 4))
            else {
                break;
            };
            let Some(&offset) = page.get((runs + 1) * 4 + run * 13) else {
                break;
            };
            if offset == 0 {
                continue;
            }
            let at = usize::from(offset) * 2;
            let Some(&first) = page.get(at) else {
                continue;
            };
            // The properties' length in words, less a byte, or in the next byte.
            let properties = if first != 0 {
                page.get(at + 1..(at + 2 * usize::from(first)).min(511))
            } else {
                page.get(at + 1)
                    .and_then(|&words| page.get(at + 2..(at + 2 + 2 * usize::from(words)).min(511)))
            };
            if properties.is_some_and(row_end) {
                ends.push((start as usize, end as usize));
            }
        }
    }
    ends.sort_unstable();
    Some(RowEnds(ends))
}

/// Whether a paragraph's properties, its style then its property modifiers, mark the
/// end of a table row.
fn row_end(properties: &[u8]) -> bool {
    let mut at = 2;
    while let Some(sprm) = u16_at(properties, at) {
        at += 2;
        let operand = match sprm >> 13 {
            0 | 1 => 1,
            2 | 4 | 5 => 2,
            3 => 4,
            7 => 3,
            _ => 1 + usize::from(properties.get(at).copied().unwrap_or(0)),
        };
        if matches!(sprm, 0x2417 | 0x244c) && properties.get(at).is_some_and(|&value| value != 0) {
            return true;
        }
        at += operand;
    }
    false
}

/// Word's marks made text: paragraph and cell ends become line ends and ` | `, a
/// field's instructions are left out and its result kept, objects and notes' marks
/// dropped. Without `rows_known`, where rows end is guessed: at a second cell mark.
fn clean(text: &str, rows_known: bool) -> String {
    let mut out = String::with_capacity(text.len());
    // Fields nest; inside each, whether its result has begun.
    let mut fields: Vec<bool> = Vec::new();
    // A row ends with a second cell mark right after its last cell's.
    let mut cell = false;
    for c in text.chars() {
        let after_cell = std::mem::replace(&mut cell, c == '\u{7}');
        match c {
            '\u{13}' => fields.push(false),
            '\u{14}' => {
                if let Some(result) = fields.last_mut() {
                    *result = true;
                }
            }
            '\u{15}' => {
                fields.pop();
            }
            _ if fields.last() == Some(&false) => {}
            '\r' | '\u{b}' | '\u{c}' => out.push('\n'),
            ROW_END => out.push('\n'),
            '\u{7}' if after_cell && !rows_known => {
                out.push('\n');
                cell = false;
            }
            '\u{7}' => out.push_str(" | "),
            '\u{1e}' => out.push('-'),
            '\u{1f}' => {}
            '\u{a0}' => out.push(' '),
            '\t' | '\n' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}
