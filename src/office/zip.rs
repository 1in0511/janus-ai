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
    /// The same by names in lower case, for a file that names a part
    /// `xl/SharedStrings.xml` where others write `xl/sharedStrings.xml`.
    folded: HashMap<String, usize>,
    inflated: Cell<usize>,
}

struct Entry {
    name: String,
    method: u16,
    compressed: usize,
    /// The size the entry says it inflates to.
    size: u64,
    offset: usize,
    encrypted: bool,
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
        let mut index = HashMap::with_capacity(count);
        let mut folded = HashMap::with_capacity(count);
        // Entries that point at data another one has are left out: many names for one
        // file would have it read again for each.
        let mut offsets = std::collections::HashSet::with_capacity(count);
        for _ in 0..count {
            if u32_at(data, at)? != 0x0201_4b50 {
                break;
            }
            let name_length = usize::from(u16_at(data, at + 28)?);
            let extra = usize::from(u16_at(data, at + 30)?);
            let comment = usize::from(u16_at(data, at + 32)?);
            let name = data.get(at + 46..at + 46 + name_length)?;
            let flags = u16_at(data, at + 8)?;
            // Names not marked as UTF-8 are in the code page of the system that made
            // the archive, GBK for Windows in Chinese.
            let name = match std::str::from_utf8(name) {
                Ok(name) => name.to_owned(),
                Err(_) if flags & 0x0800 == 0 => crate::platform::encoding::decode(name)
                    .map(|(name, _)| name)
                    .unwrap_or_else(|| String::from_utf8_lossy(name).into_owned()),
                Err(_) => String::from_utf8_lossy(name).into_owned(),
            };
            // Some tools on Windows write `xl\worksheets\sheet1.xml`.
            let name = name.replace('\\', "/");
            let offset = u32_at(data, at + 42)? as usize;
            let entry = Entry {
                name,
                method: u16_at(data, at + 10)?,
                compressed: u32_at(data, at + 20)? as usize,
                size: u64::from(u32_at(data, at + 24)?),
                offset,
                encrypted: flags & 0x0001 != 0,
            };
            at += 46 + name_length + extra + comment;
            if index.contains_key(&entry.name) || !offsets.insert(offset) {
                continue;
            }
            index.insert(entry.name.clone(), entries.len());
            folded
                .entry(entry.name.to_lowercase())
                .or_insert(entries.len());
            entries.push(entry);
        }
        Some(Self {
            data,
            entries,
            index,
            folded,
            inflated: Cell::new(0),
        })
    }

    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|entry| entry.name.as_str())
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        self.find(name).is_some()
    }

    /// The entry named `name`, or failing that one named so but for letter case.
    fn find(&self, name: &str) -> Option<usize> {
        self.index
            .get(name)
            .or_else(|| self.folded.get(&name.to_lowercase()))
            .copied()
    }

    /// Each entry's name, the size it says it inflates to, and whether it is encrypted.
    pub(super) fn listing(&self) -> impl Iterator<Item = (&str, u64, bool)> {
        self.entries
            .iter()
            .map(|entry| (entry.name.as_str(), entry.size, entry.encrypted))
    }

    /// An entry's bytes, stored or deflated; `None` if it is missing or unreadable.
    pub(super) fn read(&self, name: &str) -> Option<Vec<u8>> {
        self.read_up_to(name, ENTRY_BYTES)
    }

    /// An entry's bytes, at most `limit` of them.
    pub(crate) fn read_up_to(&self, name: &str, limit: u64) -> Option<Vec<u8>> {
        let entry = &self.entries[self.find(name)?];
        if entry.encrypted {
            return None;
        }
        let header = entry.offset;
        if u32_at(self.data, header)? != 0x0403_4b50 {
            return None;
        }
        let start = header
            + 30
            + usize::from(u16_at(self.data, header + 26)?)
            + usize::from(u16_at(self.data, header + 28)?);
        let raw = self.data.get(start..start.checked_add(entry.compressed)?)?;
        let budget =
            (TOTAL_BYTES.saturating_sub(self.inflated.get()) as u64).min(super::work_left());
        if budget == 0 && entry.size > 0 {
            return None;
        }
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
        super::spend(out.len());
        Some(out)
    }

    /// An entry as text.
    pub(super) fn text(&self, name: &str) -> Option<String> {
        self.read(name)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
    }
}
