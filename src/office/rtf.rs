//! The text of RTF files, as TextEdit and WordPad save them: paragraphs, tabs and
//! table cells, in whatever code page each font names, with fonts, colours, styles,
//! pictures and other non-text groups left out.

use std::collections::HashMap;

/// Groups that hold no text of the document's own.
const SKIPPED: [&str; 27] = [
    "colortbl",
    "stylesheet",
    "info",
    "pict",
    "object",
    "header",
    "headerl",
    "headerr",
    "headerf",
    "footer",
    "footerl",
    "footerr",
    "footerf",
    "listtable",
    "listoverridetable",
    "revtbl",
    "rsidtbl",
    "generator",
    "xmlnstbl",
    "themedata",
    "colorschememapping",
    "datastore",
    "latentstyles",
    "fldinst",
    "filetbl",
    "nonshppict",
    "expandedcolortbl",
];

#[derive(Clone, Copy)]
struct State {
    skip: bool,
    fonts: bool,
    /// Characters standing in for each `\u` character, for readers without Unicode.
    fallback: usize,
    /// The code page of the current font, if it names one.
    page: Option<&'static str>,
}

/// The text of `data`, about `budget` bytes at most; `None` if it is not RTF.
pub(super) fn text(data: &[u8], budget: usize) -> Option<String> {
    if !data.starts_with(b"{\\rtf") {
        return None;
    }
    let mut out = String::new();
    let mut pending: Vec<u8> = Vec::new();
    let mut state = State {
        skip: false,
        fonts: false,
        fallback: 1,
        page: None,
    };
    let mut saved: Vec<State> = Vec::new();
    let mut pages: HashMap<i64, &'static str> = HashMap::new();
    let mut defining = 0i64;
    let mut default_page = "cp1252";
    let mut fresh = false;
    let mut skipping = 0usize;
    // The first half of a character beyond U+FFFF, as an emoji, which RTF writes as
    // two UTF-16 halves.
    let mut high: Option<u32> = None;
    let mut at = 0;
    // `\'hh` bytes are read in the font's code page once the text around them is. A
    // font that names none, or Windows-1252, takes the document's where the bytes are
    // valid there: TextEdit writes curly quotes in Windows-1252 in a Chinese document.
    let flush = |pending: &mut Vec<u8>, out: &mut String, page: Option<&str>, default: &str| {
        if pending.is_empty() {
            return;
        }
        use crate::platform::encoding::{decode_labeled, decode_strictly};
        let text = match page {
            Some(page) => decode_labeled(pending, page),
            None => decode_strictly(pending, default).or_else(|| decode_labeled(pending, "cp1252")),
        };
        out.push_str(&text.unwrap_or_else(|| String::from_utf8_lossy(pending).into_owned()));
        pending.clear();
    };
    while at < data.len() && out.len() <= budget {
        let byte = data[at];
        at += 1;
        let page = state.page;
        match byte {
            b'{' => {
                if saved.len() >= 512 {
                    return Some(super::tidy(&out));
                }
                saved.push(state);
                fresh = true;
                skipping = 0;
            }
            b'}' => {
                if !state.skip {
                    flush(&mut pending, &mut out, page, default_page);
                }
                state = saved.pop().unwrap_or(state);
                fresh = false;
                skipping = 0;
            }
            b'\\' => {
                let Some(&next) = data.get(at) else { break };
                if !next.is_ascii_alphabetic() {
                    at += 1;
                    let symbol = match next {
                        b'\'' => {
                            let value = data
                                .get(at..at + 2)
                                .and_then(|hex| std::str::from_utf8(hex).ok())
                                .and_then(|hex| u8::from_str_radix(hex, 16).ok());
                            at += 2;
                            if let Some(value) = value
                                && !state.skip
                            {
                                if skipping > 0 {
                                    skipping -= 1;
                                } else {
                                    pending.push(value);
                                }
                            }
                            fresh = false;
                            continue;
                        }
                        b'*' => {
                            if fresh {
                                state.skip = true;
                            }
                            continue;
                        }
                        b'\\' | b'{' | b'}' => Some(next as char),
                        b'~' => Some('\u{a0}'),
                        b'_' => Some('-'),
                        b'\n' | b'\r' => Some('\n'),
                        _ => None,
                    };
                    fresh = false;
                    if let Some(symbol) = symbol
                        && !state.skip
                        && !state.fonts
                    {
                        flush(&mut pending, &mut out, page, default_page);
                        out.push(symbol);
                    }
                    continue;
                }
                let start = at;
                while at < data.len() && data[at].is_ascii_alphabetic() && at - start < 32 {
                    at += 1;
                }
                let word = std::str::from_utf8(&data[start..at]).unwrap_or_default();
                let number_start = at;
                if data.get(at) == Some(&b'-') {
                    at += 1;
                }
                while at < data.len() && data[at].is_ascii_digit() && at - number_start < 11 {
                    at += 1;
                }
                let number = std::str::from_utf8(&data[number_start..at])
                    .ok()
                    .and_then(|digits| digits.parse::<i64>().ok());
                if data.get(at) == Some(&b' ') {
                    at += 1;
                }
                let was_fresh = std::mem::replace(&mut fresh, false);
                if word == "bin" {
                    at = at.saturating_add(number.unwrap_or(0).max(0) as usize);
                    continue;
                }
                if was_fresh && word == "fonttbl" {
                    state.fonts = true;
                    state.skip = true;
                    continue;
                }
                if was_fresh && SKIPPED.contains(&word) {
                    state.skip = true;
                    continue;
                }
                if state.fonts {
                    match word {
                        "f" => defining = number.unwrap_or(0),
                        "fcharset" => {
                            if let Some(page) = number.and_then(charset) {
                                pages.insert(defining, page);
                            }
                        }
                        _ => {}
                    }
                    continue;
                }
                match word {
                    "ansicpg" => {
                        if let Some(page) = number.and_then(code_page) {
                            default_page = page;
                        }
                        continue;
                    }
                    "uc" => {
                        state.fallback = number.unwrap_or(1).clamp(0, 8) as usize;
                        continue;
                    }
                    "f" => {
                        flush(&mut pending, &mut out, page, default_page);
                        state.page = number.and_then(|font| pages.get(&font).copied());
                        continue;
                    }
                    _ => {}
                }
                if state.skip {
                    continue;
                }
                let text = match word {
                    "par" | "line" | "sect" | "page" | "row" => "\n",
                    "tab" => "\t",
                    "cell" => " | ",
                    "emdash" => "\u{2014}",
                    "endash" => "\u{2013}",
                    "bullet" => "\u{2022}",
                    "lquote" => "\u{2018}",
                    "rquote" => "\u{2019}",
                    "ldblquote" => "\u{201c}",
                    "rdblquote" => "\u{201d}",
                    "emspace" | "enspace" | "qmspace" => " ",
                    "u" => {
                        flush(&mut pending, &mut out, page, default_page);
                        let value = number.unwrap_or(0);
                        let value = if value < 0 { value + 65536 } else { value };
                        let value = u32::try_from(value).unwrap_or(0);
                        let c = match (high.take(), value) {
                            (Some(high), 0xDC00..=0xDFFF) => {
                                char::from_u32(0x10000 + ((high - 0xD800) << 10) + (value - 0xDC00))
                            }
                            (_, 0xD800..=0xDBFF) => {
                                high = Some(value);
                                None
                            }
                            _ => char::from_u32(value),
                        };
                        if let Some(c) = c {
                            out.push(c);
                        }
                        skipping = state.fallback;
                        continue;
                    }
                    _ => continue,
                };
                flush(&mut pending, &mut out, page, default_page);
                out.push_str(text);
            }
            b'\r' | b'\n' => {}
            _ => {
                fresh = false;
                if state.skip {
                    continue;
                }
                if skipping > 0 {
                    skipping -= 1;
                    continue;
                }
                if byte < 0x80 {
                    flush(&mut pending, &mut out, page, default_page);
                    out.push(byte as char);
                } else {
                    pending.push(byte);
                }
            }
        }
    }
    flush(&mut pending, &mut out, state.page, default_page);
    Some(super::tidy(&out))
}

/// The code page a font's `\fcharset` names, where it is not the document's own.
fn charset(number: i64) -> Option<&'static str> {
    Some(match number {
        128 => "cp932",
        129 => "cp949",
        134 => "cp936",
        136 => "cp950",
        161 => "cp1253",
        162 => "cp1254",
        163 => "cp1258",
        177 => "cp1255",
        178 => "cp1256",
        186 => "cp1257",
        204 => "cp1251",
        222 => "windows-874",
        238 => "cp1250",
        _ => return None,
    })
}

/// The label of a Windows code page, as `\ansicpg` names it.
pub(super) fn code_page(number: i64) -> Option<&'static str> {
    Some(match number {
        874 => "windows-874",
        932 => "cp932",
        936 => "cp936",
        949 => "cp949",
        950 => "cp950",
        1250 => "cp1250",
        1251 => "cp1251",
        1252 => "cp1252",
        1253 => "cp1253",
        1254 => "cp1254",
        1255 => "cp1255",
        1256 => "cp1256",
        1257 => "cp1257",
        1258 => "cp1258",
        _ => return None,
    })
}
