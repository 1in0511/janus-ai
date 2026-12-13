//! The text of ZIP, tar and gzip archives: the names of the files in them, then the
//! text of each one Janus reads, as it reads them on their own.

use std::collections::HashMap;

use super::zip::Archive;

/// Reads at most the given number of bytes of the file of that name.
type Reader<'a> = dyn Fn(&str, u64) -> Option<Vec<u8>> + 'a;

/// How many names the list of files gives before it says how many more there are.
const MAX_NAMES: usize = 2000;

/// Folders and files that archivers add and nobody reads.
fn clutter(name: &str) -> bool {
    name.ends_with('/')
        || name.starts_with("__MACOSX/")
        || name.rsplit('/').next().is_some_and(|file| {
            matches!(file, ".DS_Store" | "Thumbs.db" | "desktop.ini") || file.starts_with("._")
        })
}

/// The files of a ZIP archive and the text of those Janus reads, at most about `budget`
/// bytes.
pub(super) fn zip(data: &[u8], budget: usize) -> Option<String> {
    let archive = Archive::open(data)?;
    let files: Vec<(&str, u64, bool)> = archive.listing().collect();
    Some(listed(
        &files,
        &|name, limit| archive.read_up_to(name, limit),
        budget,
    ))
}

/// The files of a tar archive and the text of those Janus reads.
pub(super) fn tar(data: &[u8], budget: usize) -> Option<String> {
    let files = super::tar::files(data)?;
    // A name stored twice is the later file, as unpacking leaves it.
    let last: HashMap<&str, usize> = files
        .iter()
        .enumerate()
        .map(|(at, (name, _))| (name.as_str(), at))
        .collect();
    let listing: Vec<(&str, u64, bool)> = files
        .iter()
        .enumerate()
        .filter(|(at, (name, _))| last[name.as_str()] == *at)
        .map(|(_, (name, bytes))| (name.as_str(), bytes.len() as u64, false))
        .collect();
    Some(listed(
        &listing,
        &|name, limit| {
            let bytes = files[*last.get(name)?].1;
            Some(
                bytes[..bytes
                    .len()
                    .min(usize::try_from(limit).unwrap_or(usize::MAX))]
                    .to_vec(),
            )
        },
        budget,
    ))
}

/// The text of a gzip file: the archive it holds, as `.tar.gz` and `.tgz` files do, or
/// the one file it was made from.
pub(super) fn gzip(data: &[u8], budget: usize) -> Option<String> {
    // An archive is unpacked whole, a document as far as Janus reads one, and text no
    // further than the budget.
    let (inner, name, cut) = super::tar::gunzip(data, |start, name| {
        if super::tar::header(start) {
            u64::MAX
        } else if name.is_some_and(|name| {
            super::kind(name).is_some() || name.to_ascii_lowercase().ends_with(".pdf")
        }) {
            64 << 20
        } else {
            (budget as u64).saturating_add(4)
        }
    })?;
    if let Some(mut text) = tar(&inner, budget) {
        if cut {
            text.push_str(
                "\n[The archive is larger than Janus unpacks; the files after the first 128 MB are left out.]\n",
            );
        }
        return Some(text);
    }
    let name = name.unwrap_or_default();
    let text = readable(&name, &inner, budget)?;
    Some(if name.is_empty() {
        text
    } else {
        format!("# {name}\n\n{text}")
    })
}

/// The list of `files`, then the text of those Janus reads, at most about `budget`
/// bytes.
fn listed(files: &[(&str, u64, bool)], read: &Reader, budget: usize) -> String {
    let files: Vec<(&str, u64, bool)> = files
        .iter()
        .copied()
        .filter(|(name, ..)| !clutter(name))
        .collect();
    let mut out = format!("# Files ({})\n", files.len());
    for (name, size, encrypted) in files.iter().take(MAX_NAMES) {
        out.push_str(&format!(
            "- {name} ({}{})\n",
            size_text(*size),
            if *encrypted { ", encrypted" } else { "" }
        ));
    }
    if files.len() > MAX_NAMES {
        out.push_str(&format!("- … and {} more\n", files.len() - MAX_NAMES));
    }
    let mut left_out = 0;
    for (name, size, encrypted) in &files {
        if *encrypted {
            continue;
        }
        if out.len() > budget {
            left_out += 1;
            continue;
        }
        let room = budget - out.len();
        let Some(text) = file_text(read, name, *size, room) else {
            continue;
        };
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        out.push_str(&format!("\n## {name}\n"));
        out.push_str(text);
        out.push('\n');
    }
    if left_out > 0 {
        out.push_str(&format!(
            "\n[{left_out} more files are not shown: the text stops at the limit.]\n"
        ));
    }
    out
}

fn size_text(size: u64) -> String {
    match size {
        0..1024 => format!("{size} B"),
        1024..1_048_576 => format!("{:.1} KB", size as f64 / 1024.0),
        _ => format!("{:.1} MB", size as f64 / 1_048_576.0),
    }
}

/// The text of one file in an archive: a document, as Janus reads it on its own, or
/// text.
fn file_text(read: &Reader, name: &str, size: u64, room: usize) -> Option<String> {
    let kind = super::kind(name);
    let lower = name.to_ascii_lowercase();
    let pdf = lower.ends_with(".pdf");
    if kind.is_none() && !pdf && size > (room as u64).saturating_mul(4).max(1 << 20) {
        return None;
    }
    // Documents are read whole; text no further than the room left.
    let limit = if kind.is_some() || pdf {
        64 << 20
    } else {
        (room as u64).saturating_add(4)
    };
    let bytes = read(name, limit)?;
    readable(name, &bytes, room)
}

/// The text of a file of that name: a document, or text no longer than `room`.
fn readable(name: &str, bytes: &[u8], room: usize) -> Option<String> {
    if let Some(kind) = super::kind(name) {
        return kind
            .holds(bytes)
            .then(|| super::text(kind, bytes, room).ok())
            .flatten();
    }
    if name.to_ascii_lowercase().ends_with(".pdf") {
        return crate::pdf::text(bytes, room).ok();
    }
    if bytes.contains(&0) || image::guess_format(bytes).is_ok() {
        return None;
    }
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        // Cut inside a character at the limit.
        Err(error) if error.error_len().is_none() => {
            String::from_utf8_lossy(&bytes[..error.valid_up_to()]).into_owned()
        }
        Err(_) => crate::platform::encoding::decode(bytes)?.0,
    };
    // Text full of control characters is some binary format.
    let control = text
        .chars()
        .take(4096)
        .filter(|&c| c.is_control() && !matches!(c, '\n' | '\r' | '\t' | '\u{c}'))
        .count();
    if control > 8 {
        return None;
    }
    let mut text = text;
    if text.len() > room {
        let mut cut = room;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push_str("\n[The rest of this file is left out.]");
    }
    Some(text)
}
