//! Compound files, the small file systems of sectors that Office 97–2003 documents are
//! kept in: `.doc`, `.xls` and `.ppt` files.

use std::collections::HashSet;

const SIGNATURE: [u8; 8] = [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1];
const END_OF_CHAIN: u32 = 0xffff_fffe;

/// Whether `data` is a compound file.
pub(super) fn compound(data: &[u8]) -> bool {
    data.starts_with(&SIGNATURE)
}

pub(super) fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        data.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

pub(super) fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        data.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

/// A compound file: a small file system of streams in fixed-size sectors.
pub(super) struct Compound<'a> {
    data: &'a [u8],
    shift: u32,
    fat: Vec<u32>,
    mini_fat: Vec<u32>,
    mini_stream: Vec<u8>,
    cutoff: u32,
    /// Each stream's path, first sector and size: its name, after the names of the
    /// storages it is in and `/`.
    entries: Vec<(String, u32, u64)>,
    /// The paths of the storages, a few levels deep.
    storages: Vec<String>,
}

impl<'a> Compound<'a> {
    pub(super) fn open(data: &'a [u8]) -> Option<Self> {
        if !compound(data) {
            return None;
        }
        let shift = u32::from(u16_at(data, 0x1e)?);
        // 512-byte sectors in version 3 files, 4096-byte ones in version 4.
        if shift != 9 && shift != 12 {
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
        let mut fat = Vec::with_capacity(fat_sectors.len().min(sectors) * size / 4);
        for sector in fat_sectors.into_iter().take(sectors) {
            let at = (sector as usize + 1) << shift;
            let bytes = data.get(at..at + size)?;
            fat.extend(
                bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|entry| u32::from_le_bytes(*entry)),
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
            storages: Vec::new(),
        };
        let directory = file.chain(u32_at(data, 0x30)?, u64::MAX);
        let entries: Vec<&[u8]> = directory
            .as_chunks::<128>()
            .0
            .iter()
            .map(|entry| &entry[..])
            .collect();
        let root = entries.first()?;
        if root[0x42] == 5 {
            file.mini_stream = file.chain(u32_at(root, 0x74)?, u64::from(u32_at(root, 0x78)?));
        }
        // Each storage's streams and storages are a tree of siblings under its child.
        // Objects embedded in the file keep streams of the same names as the root's in
        // storages of their own, so a stream is known by its path.
        let mut waiting = vec![(u32_at(root, 0x4c)?, String::new(), 0)];
        let mut seen = HashSet::new();
        while let Some((id, prefix, depth)) = waiting.pop() {
            let Some(entry) = entries.get(id as usize) else {
                continue;
            };
            if !seen.insert(id) {
                continue;
            }
            waiting.push((u32_at(entry, 0x44)?, prefix.clone(), depth));
            waiting.push((u32_at(entry, 0x48)?, prefix.clone(), depth));
            let length = usize::from(u16_at(entry, 0x40)?).min(64);
            let units: Vec<u16> = entry[..length]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|unit| u16::from_le_bytes(*unit))
                .take_while(|&unit| unit != 0)
                .collect();
            let name = format!("{prefix}{}", String::from_utf16_lossy(&units));
            match entry[0x42] {
                2 => {
                    let start = u32_at(entry, 0x74)?;
                    let size = u64::from(u32_at(entry, 0x78)?);
                    file.entries.push((name, start, size));
                }
                1 if depth < 4 => {
                    waiting.push((u32_at(entry, 0x4c)?, format!("{name}/"), depth + 1));
                    file.storages.push(name);
                }
                _ => {}
            }
        }
        file.storages.sort_unstable();
        let mini_fat = file.chain(u32_at(data, 0x3c)?, u64::MAX);
        file.mini_fat = mini_fat
            .as_chunks::<4>()
            .0
            .iter()
            .map(|entry| u32::from_le_bytes(*entry))
            .collect();
        Some(file)
    }

    /// The bytes of the chain of sectors from `start`, `size` of them at most.
    fn chain(&self, start: u32, size: u64) -> Vec<u8> {
        let sector_size = 1usize << self.shift;
        let mut out = Vec::new();
        let mut sector = start;
        let mut steps = 0;
        // A chain longer than the file has sectors runs in a loop.
        let sectors = self.data.len() >> self.shift;
        while sector != END_OF_CHAIN && (out.len() as u64) < size && steps < sectors {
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

    /// Whether there is a storage at `path`.
    pub(super) fn has_storage(&self, path: &str) -> bool {
        self.storages
            .binary_search_by(|storage| storage.as_str().cmp(path))
            .is_ok()
    }

    /// The storages directly in the one at `path`, `""` for the root, by their paths.
    pub(super) fn storages(&self, path: &str) -> Vec<&str> {
        self.storages
            .iter()
            .map(String::as_str)
            .filter(|storage| {
                storage.strip_prefix(path).is_some_and(|rest| {
                    !rest.is_empty() && !rest.trim_start_matches('/').contains('/')
                }) && (path.is_empty() || storage.as_bytes().get(path.len()) == Some(&b'/'))
            })
            .collect()
    }

    /// The bytes of the stream at `name`, its path, from the small-stream area when it
    /// is small.
    /// The stream at `name`, counted against what the file being read may take: many
    /// entries may point at the same sectors.
    pub(super) fn stream(&self, name: &str) -> Option<Vec<u8>> {
        if super::work_left() == 0 {
            return None;
        }
        let out = self.read_stream(name)?;
        super::spend(out.len());
        Some(out)
    }

    fn read_stream(&self, name: &str) -> Option<Vec<u8>> {
        let &(_, start, size) = self
            .entries
            .iter()
            .find(|(entry, ..)| entry.eq_ignore_ascii_case(name))?;
        if size >= u64::from(self.cutoff) {
            return Some(self.chain(start, size));
        }
        let mini = 1usize << 6;
        let mut out = Vec::new();
        let mut sector = start;
        let mut steps = 0;
        let sectors = self.mini_stream.len().div_ceil(mini);
        while sector != END_OF_CHAIN && (out.len() as u64) < size && steps < sectors {
            let at = sector as usize * mini;
            // The small-stream area may end inside its last sector.
            let Some(bytes) = self
                .mini_stream
                .get(at..(at + mini).min(self.mini_stream.len()))
            else {
                break;
            };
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
