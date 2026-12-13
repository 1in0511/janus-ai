//! Tar archives, as Unix tools write them, and gzip files, as `gzip` and `tar -z` do.

use std::io::Read;

/// Most bytes a gzip file may inflate to; past them, later files are left out.
const MAX_INFLATED: u64 = 128 << 20;

fn checksum(header: &[u8]) -> Option<u64> {
    let field = &header[148..156];
    let text = std::str::from_utf8(field).ok()?;
    let digits = text.trim_matches(|c: char| c == '\0' || c == ' ');
    u64::from_str_radix(digits, 8).ok()
}

/// Whether a 512-byte block is a tar header: its checksum adds up, counted unsigned
/// as the standard says or signed as some old tools did.
pub(super) fn header(block: &[u8]) -> bool {
    let Some(block) = block.get(..512) else {
        return false;
    };
    let Some(stored) = checksum(block) else {
        return false;
    };
    let field = 148..156;
    let (unsigned, signed) = block
        .iter()
        .enumerate()
        .fold((0u64, 0i64), |sums, (at, &byte)| {
            let byte = if field.contains(&at) { b' ' } else { byte };
            (sums.0 + u64::from(byte), sums.1 + i64::from(byte as i8))
        });
    stored == unsigned || i64::try_from(stored).is_ok_and(|stored| stored == signed)
}

/// A number field: octal digits, or big-endian binary after a first byte with its top
/// bit set, as GNU tar writes sizes past 8 GB.
fn number(field: &[u8]) -> Option<u64> {
    if field.first().is_some_and(|byte| byte & 0x80 != 0) {
        return field[1..].iter().try_fold(0u64, |value, &byte| {
            value.checked_mul(256).map(|value| value + u64::from(byte))
        });
    }
    let text = std::str::from_utf8(field).ok()?;
    let digits = text.trim_matches(|c: char| c == '\0' || c == ' ');
    if digits.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(digits.split(['\0', ' ']).next()?, 8).ok()
}

/// Bytes up to the first NUL.
fn until_nul(bytes: &[u8]) -> &[u8] {
    bytes.split(|&byte| byte == 0).next().unwrap_or(bytes)
}

/// A name as text: UTF-8, else the code page of the system that made it.
fn name_text(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(name) => name.to_owned(),
        Err(_) => crate::platform::encoding::decode(bytes)
            .map(|(name, _)| name)
            .unwrap_or_else(|| String::from_utf8_lossy(bytes).into_owned()),
    }
}

/// The `path` of a pax extended header: records of "<length> <key>=<value>\n".
fn pax_path(mut records: &[u8]) -> Option<String> {
    let mut path = None;
    while !records.is_empty() {
        let space = records.iter().position(|&byte| byte == b' ')?;
        let length: usize = std::str::from_utf8(&records[..space]).ok()?.parse().ok()?;
        if length <= space || length > records.len() {
            break;
        }
        let record = &records[space + 1..length];
        let record = record.strip_suffix(b"\n").unwrap_or(record);
        if let Some(value) = record.strip_prefix(b"path=") {
            path = Some(name_text(value));
        }
        records = &records[length..];
    }
    path
}

/// The regular files of a tar archive, by name, with their bytes, in the order the
/// archive holds them; `None` if it is not a tar archive. A cut-off archive gives the
/// files before the cut, and of the last one what is there.
pub(super) fn files(data: &[u8]) -> Option<Vec<(String, &[u8])>> {
    if !header(data) {
        return None;
    }
    let mut files = Vec::new();
    let mut long_name: Option<String> = None;
    let mut pax: Option<String> = None;
    let mut at = 0usize;
    while let Some(block) = at.checked_add(512).and_then(|end| data.get(at..end)) {
        if block.iter().all(|&byte| byte == 0) || !header(block) {
            break;
        }
        let Some(size) = number(&block[124..136]) else {
            break;
        };
        let start = at + 512;
        let end = usize::try_from(size)
            .ok()
            .and_then(|size| start.checked_add(size));
        let body = &data[start.min(data.len())..end.unwrap_or(usize::MAX).min(data.len())];
        match block[156] {
            // A GNU long name, or long link name, for the next entry.
            b'L' => long_name = Some(name_text(until_nul(body))),
            b'K' => {}
            b'x' => {
                if let Some(path) = pax_path(body) {
                    pax = Some(path);
                }
            }
            // Settings for the whole archive.
            b'g' => {}
            kind => {
                let pending = pax.take().or(long_name.take());
                if matches!(kind, b'0' | 0 | b'7') {
                    let name = pending.unwrap_or_else(|| {
                        let name = name_text(until_nul(&block[..100]));
                        // POSIX ustar headers keep the start of a long name apart.
                        let prefix = until_nul(&block[345..500]);
                        if &block[257..263] == b"ustar\0" && !prefix.is_empty() {
                            format!("{}/{name}", name_text(prefix))
                        } else {
                            name
                        }
                    });
                    let name = name.trim_start_matches("./").to_owned();
                    if !name.is_empty() {
                        files.push((name, body));
                    }
                }
            }
        }
        let Some(next) = end
            .and_then(|end| end.checked_add(511))
            .map(|end| end / 512 * 512)
        else {
            break;
        };
        at = next;
    }
    Some(files)
}

/// The bytes of a gzip file, no more than `limit` gives for its first 512 bytes and
/// the name it keeps of the file it was made from, with that name; `None` if it is not
/// a gzip file. A cut-off or damaged one gives what inflates before the damage; the flag
/// says whether there was more than the limit.
pub(super) fn gunzip(
    data: &[u8],
    limit: impl FnOnce(&[u8], Option<&str>) -> u64,
) -> Option<(Vec<u8>, Option<String>, bool)> {
    if !data.starts_with(b"\x1f\x8b") {
        return None;
    }
    let mut decoder = flate2::read::MultiGzDecoder::new(data);
    let mut out = Vec::new();
    let start = (&mut decoder).take(512).read_to_end(&mut out);
    if start.is_err() && out.is_empty() {
        return None;
    }
    let name = decoder
        .header()
        .and_then(|header| header.filename())
        .map(name_text)
        .filter(|name| !name.is_empty());
    let limit = limit(&out, name.as_deref())
        .min(MAX_INFLATED)
        .min(super::work_left());
    if start.is_ok() && out.len() == 512 {
        let _ = (&mut decoder)
            .take((limit + 1).saturating_sub(512))
            .read_to_end(&mut out);
    }
    let cut = out.len() as u64 > limit;
    out.truncate(limit as usize);
    super::spend(out.len());
    Some((out, name, cut))
}
