//! The text of PowerPoint 97–2003 presentations (`.ppt`): the compound file's
//! `PowerPoint Document` stream, a tree of records found through the persist directory
//! the last save wrote, read slide by slide in the order of the slide list, each with its
//! speaker notes.

use super::compound::{Compound, u16_at, u32_at};
use std::collections::{HashMap, HashSet};

/// Why a `.ppt` file gives no text.
pub(super) enum Problem {
    Unreadable,
    Encrypted,
}

const DOCUMENT: u16 = 0x03e8;
const SLIDE: u16 = 0x03ee;
const SLIDE_ATOM: u16 = 0x03ef;
const NOTES: u16 = 0x03f0;
const SLIDE_PERSIST: u16 = 0x03f3;
const SLIDE_SHOW_INFO: u16 = 0x03f9;
const OUTLINE_TEXT_REFERENCE: u16 = 0x0f9e;
const TEXT_HEADER: u16 = 0x0f9f;
const TEXT_CHARACTERS: u16 = 0x0fa0;
const TEXT_BYTES: u16 = 0x0fa8;
const SLIDE_LIST: u16 = 0x0ff0;
const USER_EDIT: u16 = 0x0ff5;
const PERSIST_DIRECTORY: u16 = 0x1772;

/// A record: its type, instance, whether it holds other records, and where its data
/// lies in the stream.
#[derive(Clone, Copy)]
struct Record {
    kind: u16,
    instance: u16,
    container: bool,
    start: usize,
    end: usize,
}

/// The record at `at`, if all of it lies within `end`.
fn record(stream: &[u8], at: usize, end: usize) -> Option<Record> {
    let options = u16_at(stream, at)?;
    let kind = u16_at(stream, at + 2)?;
    let length = u32_at(stream, at + 4)? as usize;
    let start = at.checked_add(8)?;
    let record_end = start.checked_add(length)?;
    if record_end > end.min(stream.len()) {
        return None;
    }
    Some(Record {
        kind,
        instance: options >> 4,
        container: options & 0x0f == 0x0f,
        start,
        end: record_end,
    })
}

/// The records directly within `parent`.
fn children(stream: &[u8], parent: Record) -> impl Iterator<Item = Record> + '_ {
    let mut at = parent.start;
    std::iter::from_fn(move || {
        let child = record(stream, at, parent.end)?;
        at = child.end;
        Some(child)
    })
}

/// A piece of text in a slide's drawing: its own, or the place of one kept in the slide
/// list.
enum Text {
    Own(String),
    Listed(usize),
}

/// The text of a text atom, paragraphs a line each.
fn atom_text(stream: &[u8], atom: Record) -> String {
    let data = &stream[atom.start..atom.end];
    let text = if atom.kind == TEXT_CHARACTERS {
        let units: Vec<u16> = data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|unit| u16::from_le_bytes(*unit))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        data.iter().map(|&byte| char::from(byte)).collect()
    };
    text.replace(['\r', '\u{0b}'], "\n")
}

/// The texts within `parent`, in the order they are drawn, at most `room` records deep
/// and wide.
fn drawn(stream: &[u8], parent: Record, out: &mut Vec<Text>, room: &mut usize, depth: usize) {
    if depth > 32 {
        return;
    }
    for child in children(stream, parent) {
        // Text is paid for by its length: a slide listed again and again is read again.
        let cost = match child.kind {
            TEXT_CHARACTERS | TEXT_BYTES => 1 + child.end - child.start,
            _ => 1,
        };
        if *room < cost {
            *room = 0;
            return;
        }
        *room -= cost;
        match child.kind {
            TEXT_CHARACTERS | TEXT_BYTES => out.push(Text::Own(atom_text(stream, child))),
            OUTLINE_TEXT_REFERENCE => {
                if let Some(index) = u32_at(stream, child.start) {
                    out.push(Text::Listed(index as usize));
                }
            }
            _ if child.container => drawn(stream, child, out, room, depth + 1),
            _ => {}
        }
    }
}

/// A slide list entry: the slide's persist id, its id, and the texts the list keeps for
/// it, a slot for each text header.
struct Listed {
    persist: u32,
    id: u32,
    texts: Vec<String>,
}

fn slide_list(stream: &[u8], list: Record) -> Vec<Listed> {
    let mut entries: Vec<Listed> = Vec::new();
    for child in children(stream, list) {
        match child.kind {
            SLIDE_PERSIST => entries.push(Listed {
                persist: u32_at(stream, child.start).unwrap_or(0),
                id: u32_at(stream, child.start + 12).unwrap_or(0),
                texts: Vec::new(),
            }),
            TEXT_HEADER => {
                if let Some(entry) = entries.last_mut() {
                    entry.texts.push(String::new());
                }
            }
            TEXT_CHARACTERS | TEXT_BYTES => {
                if let Some(slot) = entries.last_mut().and_then(|entry| entry.texts.last_mut()) {
                    slot.push_str(&atom_text(stream, child));
                }
            }
            _ => {}
        }
    }
    entries
}

/// Where each persist id's record starts, from the persist directories of the last
/// save and the saves before it, the later winning, and the document's persist id.
fn persist_directory(stream: &[u8], edit: usize) -> Result<(HashMap<u32, usize>, u32), Problem> {
    let mut places = HashMap::new();
    let first = record(stream, edit, stream.len())
        .filter(|atom| atom.kind == USER_EDIT)
        .ok_or(Problem::Unreadable)?;
    let data = &stream[first.start..first.end];
    // A presentation saved with a password names the record that says how.
    if data.len() >= 32 && u32_at(data, 28).is_some_and(|reference| reference != 0) {
        return Err(Problem::Encrypted);
    }
    let document = u32_at(data, 16).ok_or(Problem::Unreadable)?;
    let mut edit = edit;
    let mut seen = HashSet::new();
    let mut directories = HashSet::new();
    let mut read = 0usize;
    // Saves before the last that cannot be read leave out only what they kept.
    while seen.insert(edit) && seen.len() <= 4096 {
        let Some(atom) = record(stream, edit, stream.len()).filter(|atom| atom.kind == USER_EDIT)
        else {
            break;
        };
        let data = &stream[atom.start..atom.end];
        let Some(place) = u32_at(data, 12) else {
            break;
        };
        let directory = record(stream, place as usize, stream.len())
            .filter(|directory| directories.insert(directory.start));
        if let Some(directory) = directory
            && directory.kind == PERSIST_DIRECTORY
            && read <= stream.len()
        {
            read += directory.end - directory.start;
            let data = &stream[directory.start..directory.end];
            let mut at = 0;
            while let Some(entry) = u32_at(data, at) {
                let (first, count) = (entry & 0x000f_ffff, entry >> 20);
                at += 4;
                for index in 0..count {
                    let Some(place) = u32_at(data, at) else {
                        break;
                    };
                    at += 4;
                    places.entry(first + index).or_insert(place as usize);
                }
            }
        }
        match u32_at(data, 8) {
            Some(0) | None => break,
            Some(last) => edit = last as usize,
        }
    }
    Ok((places, document))
}

/// The slides of a PowerPoint 97–2003 presentation, each with whether it is hidden, its
/// text and its speaker notes, at most about `budget` bytes.
pub(super) fn slides(data: &[u8], budget: usize) -> Result<Vec<(bool, String, String)>, Problem> {
    let file = Compound::open(data).ok_or(Problem::Unreadable)?;
    let stream = file
        .stream("PowerPoint Document")
        .ok_or(Problem::Unreadable)?;
    let user = file.stream("Current User").unwrap_or_default();
    // The current user atom: its token says whether the file is encrypted, and it names
    // the last save's edit record.
    if u32_at(&user, 12) == Some(0xf3d1_c4df) {
        return Err(Problem::Encrypted);
    }
    let edit = u32_at(&user, 16).ok_or(Problem::Unreadable)? as usize;
    let (places, document) = persist_directory(&stream, edit)?;
    let at = |persist: u32, kind: u16| {
        let place = *places.get(&persist)?;
        record(&stream, place, stream.len()).filter(|found| found.kind == kind)
    };
    let document = at(document, DOCUMENT).ok_or(Problem::Unreadable)?;
    let lists: Vec<Record> = children(&stream, document)
        .filter(|child| child.kind == SLIDE_LIST)
        .collect();
    let list = |instance| {
        lists
            .iter()
            .find(|list| list.instance == instance)
            .map(|&list| slide_list(&stream, list))
            .unwrap_or_default()
    };
    let (listed, notes) = (list(0), list(2));
    let notes: HashMap<u32, &Listed> = notes.iter().map(|entry| (entry.id, entry)).collect();
    let mut room = stream.len().saturating_mul(2).saturating_add(1024);
    let mut held = 0;
    let mut slides = Vec::new();
    for entry in &listed {
        if held > budget {
            break;
        }
        let Some(slide) = at(entry.persist, SLIDE) else {
            slides.push((false, String::new(), String::new()));
            continue;
        };
        let mut hidden = false;
        let mut notes_id = None;
        for child in children(&stream, slide) {
            match child.kind {
                SLIDE_SHOW_INFO => {
                    hidden = u16_at(&stream, child.start + 10).is_some_and(|flags| flags & 4 != 0);
                }
                SLIDE_ATOM => notes_id = u32_at(&stream, child.start + 16),
                _ => {}
            }
        }
        let text = page_text(&stream, slide, &entry.texts, &mut room, budget - held);
        let left = budget.saturating_sub(held + text.len());
        let notes = notes_id
            .and_then(|id| notes.get(&id))
            .and_then(|entry| Some((at(entry.persist, NOTES)?, &entry.texts)))
            .map(|(page, texts)| page_text(&stream, page, texts, &mut room, left))
            .unwrap_or_default();
        held += text.len() + notes.len() + 16;
        slides.push((hidden, text, notes));
    }
    if slides.is_empty() {
        return Err(Problem::Unreadable);
    }
    Ok(slides)
}

/// The text of a slide or notes page: what its drawing shows, in order, taking the
/// texts the slide list keeps for it where the drawing refers to them, and those it
/// does not refer to after; about `budget` bytes at most.
fn page_text(
    stream: &[u8],
    page: Record,
    listed: &[String],
    room: &mut usize,
    budget: usize,
) -> String {
    let mut texts = Vec::new();
    drawn(stream, page, &mut texts, room, 0);
    let mut used = vec![false; listed.len()];
    let mut parts: Vec<&str> = Vec::new();
    for text in &texts {
        match text {
            Text::Own(text) => parts.push(text),
            Text::Listed(index) => {
                if let Some(text) = listed.get(*index) {
                    used[*index] = true;
                    parts.push(text);
                }
            }
        }
    }
    for (text, used) in listed.iter().zip(used) {
        if !used {
            parts.push(text);
        }
    }
    let mut out = String::new();
    for part in parts {
        if out.len() > budget {
            break;
        }
        let part = part.trim();
        // A lone `*` is where PowerPoint puts the slide number.
        if part.is_empty() || part == "*" {
            continue;
        }
        out.push_str(part);
        out.push('\n');
    }
    out
}
