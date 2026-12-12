//! Reading entries out of a ZIP archive, as Office files are.

use std::{cell::Cell, collections::HashMap, io::Read};

/// Most bytes one entry, and all entries together, may inflate to.
const ENTRY_BYTES: u64 = 64 * 1024 * 1024;
const TOTAL_BYTES: usize = 256 * 1024 * 1024;

pub(crate) struct Archive<'a> {
    data: &'a [u8],
    entries: Vec<Entry>,
    /// Each name's first entry, so finding one does not walk tens of thousands.
    index: HashMap<String, usize>,
    inflated: Cell<usize>,
}

struct Entry {
    name: String,
    method: u16,
    compressed: usize,
    offset: usize,
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

impl<'a> Archive<'a> {
    /// The archive's entries, from its central directory; `None` if it is not a ZIP file.
    pub(crate) fn open(data: &'a [u8]) -> Option<Self> {
        if !data.starts_with(b"PK\x03\x04") {
            return None;
        }
        let last = data.len().checked_sub(22)?;
        let end = (last.saturating_sub(65_535)..=last)
            .rev()
            .find(|&at| data[at..at + 4] == *b"PK\x05\x06")?;
        let count = usize::from(u16_at(data, end + 10)?);
        let mut at = u32_at(data, end + 16)? as usize;
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            if u32_at(data, at)? != 0x0201_4b50 {
                break;
            }
            let name_length = usize::from(u16_at(data, at + 28)?);
            let extra = usize::from(u16_at(data, at + 30)?);
            let comment = usize::from(u16_at(data, at + 32)?);
            let name = data.get(at + 46..at + 46 + name_length)?;
            entries.push(Entry {
                name: String::from_utf8_lossy(name).into_owned(),
                method: u16_at(data, at + 10)?,
                compressed: u32_at(data, at + 20)? as usize,
                offset: u32_at(data, at + 42)? as usize,
            });
            at += 46 + name_length + extra + comment;
        }
        let mut index = HashMap::with_capacity(entries.len());
        for (at, entry) in entries.iter().enumerate() {
            index.entry(entry.name.clone()).or_insert(at);
        }
        Some(Self {
            data,
            entries,
            index,
            inflated: Cell::new(0),
        })
    }

    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|entry| entry.name.as_str())
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        self.index.contains_key(name)
    }

    /// An entry's bytes, stored or deflated; `None` if it is missing or unreadable.
    pub(super) fn read(&self, name: &str) -> Option<Vec<u8>> {
        self.read_up_to(name, ENTRY_BYTES)
    }

    /// An entry's bytes, at most `limit` of them.
    pub(crate) fn read_up_to(&self, name: &str, limit: u64) -> Option<Vec<u8>> {
        let entry = &self.entries[*self.index.get(name)?];
        let header = entry.offset;
        if u32_at(self.data, header)? != 0x0403_4b50 {
            return None;
        }
        let start = header
            + 30
            + usize::from(u16_at(self.data, header + 26)?)
            + usize::from(u16_at(self.data, header + 28)?);
        let raw = self.data.get(start..start.checked_add(entry.compressed)?)?;
        let budget = TOTAL_BYTES.saturating_sub(self.inflated.get()) as u64;
        let mut out = Vec::new();
        match entry.method {
            0 => out.extend_from_slice(&raw[..raw.len().min(budget.min(limit) as usize)]),
            8 => {
                flate2::read::DeflateDecoder::new(raw)
                    .take(limit.min(budget))
                    .read_to_end(&mut out)
                    .ok()?;
            }
            _ => return None,
        }
        self.inflated.set(self.inflated.get() + out.len());
        Some(out)
    }

    /// An entry as text.
    pub(super) fn text(&self, name: &str) -> Option<String> {
        self.read(name)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
    }
}
