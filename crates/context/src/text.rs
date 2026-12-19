//! Text estimates and cuts share the same character counts. Offsets exposed
//! to recall are always actual UTF-8 byte offsets, never weighted lengths.

use super::{Policy, policy::Limits};

#[derive(Clone, Copy, Default)]
pub struct TextSize {
    bytes: usize,
    non_ascii: usize,
}

impl TextSize {
    pub fn measure(text: &str) -> Self {
        Self {
            bytes: text.len(),
            non_ascii: text.chars().filter(|c| !c.is_ascii()).count(),
        }
    }

    /// Round only after combining the chunks, so stream boundaries do not
    /// change the estimate.
    pub fn append(self, text: &str) -> Self {
        let more = Self::measure(text);
        Self {
            bytes: self.bytes.saturating_add(more.bytes),
            non_ascii: self.non_ascii.saturating_add(more.non_ascii),
        }
    }

    pub fn tokens(self) -> usize {
        self.bytes.div_ceil(4).saturating_add(self.non_ascii)
    }

    pub fn weight(self) -> usize {
        self.bytes.saturating_add(self.non_ascii.saturating_mul(4))
    }

    // Attachments keep their own heuristic for code and logs.
    fn file_tokens(self) -> usize {
        self.bytes.div_ceil(3) + self.non_ascii.div_ceil(2)
    }
}

pub fn text_tokens(text: &str) -> usize {
    TextSize::measure(text).tokens()
}

pub fn weight(text: &str) -> usize {
    TextSize::measure(text).weight()
}

pub fn attachment_tokens(text: &str) -> usize {
    TextSize::measure(text).file_tokens()
}

/// The longest prefix within the given weight. A non-ASCII character costs
/// its bytes plus four, so a three-byte Chinese character weighs seven.
pub fn head(text: &str, mut room: usize) -> &str {
    for (i, c) in text.char_indices() {
        let cost = char_weight(c);
        if cost > room {
            return &text[..i];
        }
        room -= cost;
    }
    text
}

pub fn tail(text: &str, mut room: usize) -> &str {
    for (i, c) in text.char_indices().rev() {
        let cost = char_weight(c);
        if cost > room {
            return &text[i + c.len_utf8()..];
        }
        room -= cost;
    }
    text
}

fn char_weight(c: char) -> usize {
    if c.is_ascii() { 1 } else { c.len_utf8() + 4 }
}

/// Markers and reference strings are added by the caller. Whole values borrow
/// the input, and a cut favours the end where command summaries usually are.
pub fn clipped_ends(text: &str, room: usize) -> Option<(&str, &str)> {
    if text.len() <= room && weight(text) <= room {
        return None;
    }
    let start = head(text, room / 4);
    let end = tail(&text[start.len()..], room - weight(start));
    Some((start, end))
}

/// The start of the character at this byte offset, or the end of the string.
pub fn byte_floor(text: &str, offset: usize) -> usize {
    Limits::floor(text, offset)
}

/// For display and storage, both allowances are raw UTF-8 bytes. Keep only
/// whole characters, even when a cut falls in the middle of one.
pub fn byte_ends(text: &str, front: usize, back: usize) -> Option<(&str, &str)> {
    if text.len() <= front.saturating_add(back) {
        return None;
    }
    let start = Limits::floor(text, front);
    let end = Limits::ceil(text, text.len() - back);
    Some((&text[..start], &text[end..]))
}

pub struct Page<'a> {
    pub offset: usize,
    pub content: &'a str,
    pub next: Option<usize>,
}

/// An offset into a character starts at that character. The minimum page
/// weight is eight so even a four-byte character can always be read.
pub fn page(text: &str, offset: usize, room: usize) -> Page<'_> {
    let offset = byte_floor(text, offset);
    let content = head(&text[offset..], room.max(8));
    let end = offset + content.len();
    Page {
        offset,
        content,
        next: (end < text.len()).then_some(end),
    }
}

/// An attachment that exceeded its share gets a third for each end and a
/// third for the notice. Prefer whole lines when at least half the cut fits.
pub fn attachment_ends(text: &str, share: usize) -> (&str, &str) {
    let quota = share / 3;
    let mut start = 0;
    let mut wide = 0;
    for (at, c) in text.char_indices() {
        wide += usize::from(!c.is_ascii());
        let end = at + c.len_utf8();
        let size = TextSize {
            bytes: end,
            non_ascii: wide,
        };
        if size.file_tokens() > quota {
            break;
        }
        start = end;
    }
    let mut end = text.len();
    let mut wide = 0;
    for (at, c) in text.char_indices().rev() {
        wide += usize::from(!c.is_ascii());
        let size = TextSize {
            bytes: text.len() - at,
            non_ascii: wide,
        };
        if at < start || size.file_tokens() > quota {
            break;
        }
        end = at;
    }
    if let Some(line) = text[..start].rfind('\n')
        && line >= start / 2
    {
        start = line + 1;
    }
    if let Some(line) = text[end..].find('\n')
        && line <= (text.len() - end) / 2
    {
        end += line + 1;
    }
    (&text[..start], &text[end..])
}
