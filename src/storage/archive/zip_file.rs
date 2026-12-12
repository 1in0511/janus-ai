//! One file out of a ZIP archive on disk, read without loading the archive: ChatGPT's
//! exports carry every picture and recording of the account and run to gigabytes,
//! past what plain ZIP records can describe (ZIP64).

use std::io::{Read, Seek, SeekFrom};

/// The most a central directory may take, many times what an export with hundreds of
/// thousands of files needs.
const MAX_DIRECTORY_BYTES: u64 = 256 << 20;

struct Entry {
    name: String,
    method: u16,
    compressed: u64,
    offset: u64,
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(data: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(data.get(at..at + 8)?.try_into().ok()?))
}

fn read_at(file: &mut (impl Read + Seek), offset: u64, length: u64) -> Option<Vec<u8>> {
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut bytes = Vec::new();
    file.take(length).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 == length).then_some(bytes)
}

/// Where the central directory is and how many entries it lists.
fn directory(file: &mut (impl Read + Seek)) -> Option<(u64, u64, u64)> {
    let length = file.seek(SeekFrom::End(0)).ok()?;
    let tail_length = length.min(22 + 65_535 + 20);
    let tail_start = length - tail_length;
    let tail = read_at(file, tail_start, tail_length)?;
    let end = (0..tail.len().checked_sub(21)?)
        .rev()
        .find(|&at| tail[at..at + 4] == *b"PK\x05\x06")?;
    let count = u64::from(u16_at(&tail, end + 10)?);
    let size = u64::from(u32_at(&tail, end + 12)?);
    let offset = u64::from(u32_at(&tail, end + 16)?);
    if count != 0xffff && size != 0xffff_ffff && offset != 0xffff_ffff {
        return Some((offset, size, count));
    }
    // ZIP64: a locator just before the end record points at the larger record.
    let locator = end.checked_sub(20)?;
    if tail[locator..locator + 4] != *b"PK\x06\x07" {
        return None;
    }
    let record = read_at(file, u64_at(&tail, locator + 8)?, 56)?;
    if record[..4] != *b"PK\x06\x06" {
        return None;
    }
    Some((
        u64_at(&record, 48)?,
        u64_at(&record, 40)?,
        u64_at(&record, 32)?,
    ))
}

fn entries(file: &mut (impl Read + Seek)) -> Option<Vec<Entry>> {
    let (offset, size, count) = directory(file)?;
    if size > MAX_DIRECTORY_BYTES {
        return None;
    }
    let data = read_at(file, offset, size)?;
    let mut entries = Vec::new();
    let mut at = 0;
    for _ in 0..count {
        if u32_at(&data, at)? != 0x0201_4b50 {
            break;
        }
        let name_length = usize::from(u16_at(&data, at + 28)?);
        let extra_length = usize::from(u16_at(&data, at + 30)?);
        let comment = usize::from(u16_at(&data, at + 32)?);
        let name = data.get(at + 46..at + 46 + name_length)?;
        let extra = data.get(at + 46 + name_length..at + 46 + name_length + extra_length)?;
        let mut uncompressed = u64::from(u32_at(&data, at + 24)?);
        let mut compressed = u64::from(u32_at(&data, at + 20)?);
        let mut local = u64::from(u32_at(&data, at + 42)?);
        // ZIP64 sizes and offset, those the record marks as too large, in order.
        let mut field = 0;
        while let (Some(id), Some(length)) = (u16_at(extra, field), u16_at(extra, field + 2)) {
            let body = extra.get(field + 4..field + 4 + usize::from(length))?;
            if id == 1 {
                let mut values = body
                    .chunks_exact(8)
                    .map(|value| u64::from_le_bytes(value.try_into().expect("eight bytes")));
                for value in [&mut uncompressed, &mut compressed, &mut local] {
                    if *value == 0xffff_ffff {
                        *value = values.next()?;
                    }
                }
            }
            field += 4 + usize::from(length);
        }
        entries.push(Entry {
            name: String::from_utf8_lossy(name).into_owned(),
            method: u16_at(&data, at + 10)?,
            compressed,
            offset: local,
        });
        at += 46 + name_length + extra_length + comment;
    }
    Some(entries)
}

/// The file in the archive whose name `wanted` picks, the shortest such name if there
/// are several, as at most `limit` bytes. `Err(())` when the archive cannot be read,
/// `Ok(None)` when it has no such file.
#[allow(clippy::result_unit_err)]
pub(super) fn read(
    file: &mut (impl Read + Seek),
    wanted: impl Fn(&str) -> bool,
    limit: u64,
) -> Result<Option<Vec<u8>>, ()> {
    let entries = entries(file).ok_or(())?;
    let Some(entry) = entries
        .iter()
        .filter(|entry| wanted(&entry.name))
        .min_by_key(|entry| entry.name.len())
    else {
        return Ok(None);
    };
    let header = read_at(file, entry.offset, 30).ok_or(())?;
    if header[..4] != *b"PK\x03\x04" {
        return Err(());
    }
    let start = entry.offset
        + 30
        + u64::from(u16_at(&header, 26).ok_or(())?)
        + u64::from(u16_at(&header, 28).ok_or(())?);
    file.seek(SeekFrom::Start(start)).map_err(|_| ())?;
    let raw = file.take(entry.compressed);
    let mut out = Vec::new();
    match entry.method {
        0 => raw.take(limit).read_to_end(&mut out),
        8 => flate2::read::DeflateDecoder::new(raw)
            .take(limit)
            .read_to_end(&mut out),
        _ => return Err(()),
    }
    .map_err(|_| ())?;
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// A stored ZIP64 archive of `entries`, with every size and offset in the
    /// ZIP64 field and the end records ZIP64 asks for.
    fn zip64(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data) in entries {
            let offset = out.len() as u64;
            let mut extra = vec![1, 0, 24, 0];
            for value in [data.len() as u64, data.len() as u64, offset] {
                extra.extend(value.to_le_bytes());
            }
            out.extend(b"PK\x03\x04\x2d\0\0\0\0\0\0\0\0\0\0\0\0\0");
            out.extend([0xff; 8]);
            out.extend((name.len() as u16).to_le_bytes());
            out.extend(0u16.to_le_bytes());
            out.extend(name.as_bytes());
            out.extend(*data);
            central.extend(b"PK\x01\x02\x2d\0\x2d\0\0\0\0\0\0\0\0\0\0\0\0\0");
            central.extend([0xff; 8]);
            central.extend((name.len() as u16).to_le_bytes());
            central.extend((extra.len() as u16).to_le_bytes());
            // Comment length, disk, attributes, then the offset ZIP64 gives.
            central.extend([0; 10]);
            central.extend([0xff; 4]);
            central.extend(name.as_bytes());
            central.extend(&extra);
        }
        let directory = out.len() as u64;
        out.extend(&central);
        let record = out.len() as u64;
        out.extend(b"PK\x06\x06");
        out.extend(44u64.to_le_bytes());
        out.extend([0x2d, 0, 0x2d, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        out.extend((entries.len() as u64).to_le_bytes());
        out.extend((entries.len() as u64).to_le_bytes());
        out.extend((central.len() as u64).to_le_bytes());
        out.extend(directory.to_le_bytes());
        out.extend(b"PK\x06\x07\0\0\0\0");
        out.extend(record.to_le_bytes());
        out.extend(1u32.to_le_bytes());
        out.extend(b"PK\x05\x06\0\0\0\0\xff\xff\xff\xff");
        out.extend([0xff; 8]);
        out.extend([0, 0]);
        out
    }

    #[test]
    fn a_file_is_found_in_plain_and_zip64_archives() {
        let wanted = |name: &str| name.ends_with("conversations.json");
        let plain = crate::office::tests::zip(
            &[
                ("a/conversations.json", "[2]"),
                ("conversations.json", "[1]"),
            ],
            &[],
        );
        assert_eq!(
            read(&mut Cursor::new(plain), wanted, 100),
            Ok(Some(b"[1]".to_vec()))
        );
        let large = zip64(&[("image.png", b"\x89PNG"), ("conversations.json", b"[3]")]);
        assert_eq!(
            read(&mut Cursor::new(&large), wanted, 100),
            Ok(Some(b"[3]".to_vec()))
        );
        assert_eq!(
            read(&mut Cursor::new(&large), |name| name == "missing", 100),
            Ok(None)
        );
        assert_eq!(
            read(&mut Cursor::new(b"PK\x03\x04 cut"), wanted, 100),
            Err(())
        );
        for end in 0..large.len() {
            let _ = read(&mut Cursor::new(&large[..end]), wanted, 100);
        }
    }
}
