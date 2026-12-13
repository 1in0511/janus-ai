//! The text of Word 97–2003 documents (`.doc`), as Word and WPS still save them: the
//! compound file's `WordDocument` stream, read in the order its piece table gives.

use std::collections::HashSet;

const SIGNATURE: [u8; 8] = [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1];
const END_OF_CHAIN: u32 = 0xffff_fffe;

/// Whether `data` is a compound file, as `.doc`, `.xls` and `.ppt` files are.
pub(super) fn compound(data: &[u8]) -> bool {
    data.starts_with(&SIGNATURE)
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        data.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        data.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

/// A compound file: a small file system of streams in fixed-size sectors.
struct Compound<'a> {
    data: &'a [u8],
    shift: u32,
    fat: Vec<u32>,
    mini_fat: Vec<u32>,
    mini_stream: Vec<u8>,
    cutoff: u32,
    /// Each stream's name, first sector and size.
    entries: Vec<(String, u32, u64)>,
}

impl<'a> Compound<'a> {
    fn open(data: &'a [u8]) -> Option<Self> {
        if !compound(data) {
            return None;
        }
        let shift = u32::from(u16_at(data, 0x1e)?);
        if !(7..=16).contains(&shift) {
            return None;
        }
        let size = 1usize << shift;
        let sectors = data.len() / size;
        // The sectors that hold the allocation table: 109 named in the header, then
        // chains of sectors naming more.
        let mut fat_sectors = Vec::new();
        for index in 0..109 {
            let sector = u32_at(data, 0x4c + index * 4)?;
            if sector as usize >= sectors {
                break;
            }
            fat_sectors.push(sector);
        }
        let mut next = u32_at(data, 0x44)?;
        let mut seen = HashSet::new();
        while (next as usize) < sectors && seen.insert(next) {
            let at = (next as usize + 1) << shift;
            for index in 0..size / 4 - 1 {
                let sector = u32_at(data, at + index * 4)?;
                if (sector as usize) < sectors {
                    fat_sectors.push(sector);
                }
            }
            next = u32_at(data, at + size - 4)?;
        }
        let mut fat = Vec::with_capacity(fat_sectors.len() * size / 4);
        for sector in fat_sectors.into_iter().take(sectors) {
            let at = (sector as usize + 1) << shift;
            let bytes = data.get(at..at + size)?;
            fat.extend(
                bytes
                    .chunks_exact(4)
                    .map(|entry| u32::from_le_bytes(entry.try_into().unwrap_or_default())),
            );
        }
        let mut file = Self {
            data,
            shift,
            fat,
            mini_fat: Vec::new(),
            mini_stream: Vec::new(),
            cutoff: u32_at(data, 0x38)?,
            entries: Vec::new(),
        };
        let directory = file.chain(u32_at(data, 0x30)?, u64::MAX);
        for entry in directory.chunks_exact(128) {
            let length = usize::from(u16_at(entry, 0x40)?).min(64);
            let units: Vec<u16> = entry[..length]
                .chunks_exact(2)
                .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
                .take_while(|&unit| unit != 0)
                .collect();
            let name = String::from_utf16_lossy(&units);
            let kind = entry[0x42];
            let start = u32_at(entry, 0x74)?;
            let size = u64::from(u32_at(entry, 0x78)?);
            if kind == 5 {
                file.mini_stream = file.chain(start, size);
            }
            if kind == 2 {
                file.entries.push((name, start, size));
            }
        }
        let mini_fat = file.chain(u32_at(data, 0x3c)?, u64::MAX);
        file.mini_fat = mini_fat
            .chunks_exact(4)
            .map(|entry| u32::from_le_bytes(entry.try_into().unwrap_or_default()))
            .collect();
        Some(file)
    }

    /// The bytes of the chain of sectors from `start`, `size` of them at most.
    fn chain(&self, start: u32, size: u64) -> Vec<u8> {
        let sector_size = 1usize << self.shift;
        let mut out = Vec::new();
        let mut sector = start;
        let mut steps = 0;
        while sector != END_OF_CHAIN && (out.len() as u64) < size && steps <= self.fat.len() {
            let at = (sector as usize + 1) << self.shift;
            let Some(bytes) = self.data.get(at..at + sector_size) else {
                break;
            };
            out.extend_from_slice(bytes);
            sector = self
                .fat
                .get(sector as usize)
                .copied()
                .unwrap_or(END_OF_CHAIN);
            steps += 1;
        }
        out.truncate(size.min(out.len() as u64) as usize);
        out
    }

    /// The bytes of the stream `name`, from the small-stream area when it is small.
    fn stream(&self, name: &str) -> Option<Vec<u8>> {
        let &(_, start, size) = self.entries.iter().find(|(entry, ..)| entry == name)?;
        if size >= u64::from(self.cutoff) {
            return Some(self.chain(start, size));
        }
        let mini = 1usize << 6;
        let mut out = Vec::new();
        let mut sector = start;
        let mut steps = 0;
        while sector != END_OF_CHAIN && (out.len() as u64) < size && steps <= self.mini_fat.len() {
            let at = sector as usize * mini;
            let bytes = self.mini_stream.get(at..at + mini)?;
            out.extend_from_slice(bytes);
            sector = self
                .mini_fat
                .get(sector as usize)
                .copied()
                .unwrap_or(END_OF_CHAIN);
            steps += 1;
        }
        out.truncate(size.min(out.len() as u64) as usize);
        Some(out)
    }
}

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
