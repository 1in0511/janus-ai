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
    if flags & 0x0100 != 0 || flags & 0x8000 != 0 {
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
    let places = longs_at + 2 + longs * 4 + 2;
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
            out.push_str(&text);
        } else {
            let from = place as usize;
            let bytes = word
                .get(from..from.saturating_add(characters.saturating_mul(2)))
                .unwrap_or_default();
            let units: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
                .collect();
            out.push_str(&String::from_utf16_lossy(&units));
        }
        taken += characters;
    }
    Ok(super::tidy(&clean(&out)))
}

/// Word's marks made text: paragraph and cell ends become line ends and ` | `, a
/// field's instructions are left out and its result kept, objects and notes' marks
/// dropped.
fn clean(text: &str) -> String {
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
            '\u{7}' if after_cell => {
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
