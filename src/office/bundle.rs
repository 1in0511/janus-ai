//! The text of ZIP archives: the names of the files in them, then the text of each one
//! Janus reads, as it reads them on their own.

use super::zip::Archive;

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

/// The files of an archive and the text of those Janus reads, at most about `budget`
/// bytes.
pub(super) fn text(data: &[u8], budget: usize) -> Option<String> {
    let archive = Archive::open(data)?;
    let files: Vec<(&str, u64, bool)> = archive
        .listing()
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
        let Some(text) = file_text(&archive, name, *size, room) else {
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
    Some(out)
}

fn size_text(size: u64) -> String {
    match size {
        0..1024 => format!("{size} B"),
        1024..1_048_576 => format!("{:.1} KB", size as f64 / 1024.0),
        _ => format!("{:.1} MB", size as f64 / 1_048_576.0),
    }
}

/// The text of one file in the archive: an Office file, a PDF, or text; archives and
/// messages inside it are only named.
fn file_text(archive: &Archive, name: &str, size: u64, room: usize) -> Option<String> {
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
    let bytes = archive.read_up_to(name, limit)?;
    if let Some(kind) = kind {
        return kind
            .holds(&bytes)
            .then(|| super::text(kind, &bytes, room).ok())
            .flatten();
    }
    if pdf {
        return crate::pdf::text(&bytes, room).ok();
    }
    if bytes.contains(&0) || image::guess_format(&bytes).is_ok() {
        return None;
    }
    let text = match std::str::from_utf8(&bytes) {
        Ok(text) => text.to_owned(),
        // Cut inside a character at the limit.
        Err(error) if error.error_len().is_none() => {
            String::from_utf8_lossy(&bytes[..error.valid_up_to()]).into_owned()
        }
        Err(_) => crate::platform::encoding::decode(&bytes)?.0,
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
