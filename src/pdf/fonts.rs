//! How a font's character codes become text, and how far each moves the pen.

use super::{
    document::Document,
    objects::{Dict, Object, Parser, code},
};
use std::{cell::RefCell, collections::HashMap};

/// Codes a font's maps may name in all, many times what any real font uses.
const MAX_MAP_ENTRIES: usize = 1 << 18;
/// Codes all the fonts of a document may name: thousands of fonts that share one map
/// naming every code would otherwise each hold a copy of it.
pub(super) const MAX_DOCUMENT_MAP_ENTRIES: usize = 1 << 20;

pub(super) struct Font {
    /// Byte lengths of codes, from a CMap's code space: (length, first, last).
    ranges: Vec<(usize, u32, u32)>,
    /// Code length when no range applies: 1 for simple fonts, 2 for composite ones.
    length: usize,
    unicode: HashMap<u32, String>,
    /// Codes are UTF-16 code units, as with the predefined `Uni…-UCS2` CMaps.
    utf16: bool,
    /// A simple font's characters by code, from its encoding.
    simple: Option<Vec<Option<char>>>,
    /// The character set whose bytes the codes are, as with the predefined
    /// `GBK-EUC-H`, `ETen-B5-H` or `90ms-RKSJ-H` CMaps, by the label the system's
    /// converter knows it by.
    charset: Option<&'static str>,
    /// Codes already read in `charset`, so each is converted once.
    decoded: RefCell<HashMap<u32, Option<String>>>,
    widths: HashMap<u32, f64>,
    default_width: f64,
}

impl Font {
    /// The font `dict`, its maps naming at most `budget` codes, which is reduced by
    /// what they name.
    pub(super) fn load(document: &Document, dict: &Dict, budget: &mut usize) -> Self {
        let composite = document.get(dict, b"Subtype").name() == Some(b"Type0");
        let mut font = Self {
            ranges: Vec::new(),
            length: if composite { 2 } else { 1 },
            unicode: HashMap::new(),
            utf16: false,
            simple: None,
            charset: None,
            decoded: RefCell::default(),
            widths: HashMap::new(),
            default_width: if composite { 1.0 } else { 0.5 },
        };
        if composite {
            font.composite(document, dict, budget);
        } else {
            font.simple(document, dict);
        }
        if let Object::Stream(stream, raw) = document.get(dict, b"ToUnicode")
            && let Some(data) = document.decode(stream, raw)
        {
            font.read_cmap(&data, true, budget);
        }
        font
    }

    fn composite(&mut self, document: &Document, dict: &Dict, budget: &mut usize) {
        let mut identity = false;
        match document.get(dict, b"Encoding") {
            Object::Name(name) => {
                let name = String::from_utf8_lossy(name);
                identity = name.starts_with("Identity");
                self.utf16 =
                    name.starts_with("Uni") && name.contains("UCS2") || name.contains("UTF16");
                if !identity && !self.utf16 {
                    self.charset = charset(&name);
                    self.ranges = match self.charset {
                        // Shift-JIS: ASCII and half-width katakana in one byte.
                        Some("cp932") => vec![
                            (1, 0, 0x80),
                            (1, 0xa0, 0xdf),
                            (2, 0x8140, 0x9ffc),
                            (2, 0xe040, 0xfcfc),
                        ],
                        Some("euc-jp") => vec![(1, 0, 0x80), (2, 0x8ea1, 0xfefe)],
                        // GBK, Big Five and the like: ASCII in one byte, the rest in two.
                        _ => vec![(1, 0, 0x80), (2, 0x8140, 0xfefe)],
                    };
                }
            }
            Object::Stream(stream, raw) => {
                if let Some(data) = document.decode(stream, raw) {
                    self.read_cmap(&data, false, budget);
                }
            }
            _ => identity = true,
        }
        let descendant = document
            .get(dict, b"DescendantFonts")
            .array()
            .and_then(|fonts| fonts.first())
            .map(|font| document.resolve(font))
            .and_then(Object::dict);
        let Some(descendant) = descendant else {
            return;
        };
        if let Some(width) = document.number(descendant, b"DW") {
            self.default_width = width / 1000.0;
        }
        // Widths are by CID, which only the identity encoding makes the code.
        if !identity {
            return;
        }
        let Some(items) = document.get(descendant, b"W").array() else {
            return;
        };
        // Two-byte codes are CIDs up to 0xFFFF; the budget bounds the work however
        // many entries the array has.
        let start = MAX_MAP_ENTRIES.min(*budget);
        let mut entries = start;
        let mut at = 0;
        while at + 1 < items.len() && entries > 0 {
            let Some(first) = document.resolve(&items[at]).number() else {
                break;
            };
            let first = first.clamp(0.0, 65535.0) as u32;
            match document.resolve(&items[at + 1]) {
                Object::Array(widths) => {
                    let count = widths.len().min(65536 - first as usize).min(entries);
                    entries -= count.max(1);
                    for (offset, width) in widths.iter().take(count).enumerate() {
                        if let Some(width) = document.resolve(width).number() {
                            self.widths.insert(first + offset as u32, width / 1000.0);
                        }
                    }
                    at += 2;
                }
                last => {
                    let (Some(last), Some(width)) = (
                        last.number(),
                        items.get(at + 2).and_then(|w| document.resolve(w).number()),
                    ) else {
                        break;
                    };
                    let last = last.clamp(0.0, 65535.0) as u32;
                    let count = (last.saturating_sub(first) as usize + 1).min(entries);
                    entries -= count;
                    for code in (first..=last).take(count) {
                        self.widths.insert(code, width / 1000.0);
                    }
                    at += 3;
                }
            }
        }
        *budget -= start - entries;
    }

    fn simple(&mut self, document: &Document, dict: &Dict) {
        let scale = match document.get(dict, b"FontMatrix").array() {
            Some(matrix) => matrix
                .first()
                .and_then(|value| document.resolve(value).number())
                .unwrap_or(0.001),
            None => 0.001,
        };
        let descriptor = document.get(dict, b"FontDescriptor").dict();
        if let Some(width) = descriptor.and_then(|d| document.number(d, b"MissingWidth")) {
            self.default_width = width * scale;
        }
        if let Object::Name(base) = document.get(dict, b"BaseFont")
            && base.starts_with(b"Courier")
        {
            self.default_width = 0.6;
        }
        let first = document
            .number(dict, b"FirstChar")
            .unwrap_or(0.0)
            .clamp(0.0, 255.0) as u32;
        if let Some(widths) = document.get(dict, b"Widths").array() {
            for (offset, width) in widths.iter().enumerate().take(256) {
                if let Some(width) = document.resolve(width).number() {
                    self.widths.insert(first + offset as u32, width * scale);
                }
            }
        }
        let (base, differences) = match document.get(dict, b"Encoding") {
            Object::Name(name) => (Some(name.as_slice()), None),
            Object::Dict(encoding) => (
                document.get(encoding, b"BaseEncoding").name(),
                document.get(encoding, b"Differences").array(),
            ),
            _ => (None, None),
        };
        let mut table: Vec<Option<char>> = (0..=255u8)
            .map(|byte| {
                if base == Some(b"MacRomanEncoding") {
                    mac_roman(byte)
                } else {
                    win_ansi(byte)
                }
            })
            .collect();
        let mut code = 0usize;
        for item in differences.unwrap_or_default() {
            match document.resolve(item) {
                Object::Number(number) => code = number.clamp(0.0, 256.0) as usize,
                Object::Name(name) => {
                    if let Some(slot) = table.get_mut(code) {
                        *slot = glyph(name).and_then(|text| {
                            let mut chars = text.chars();
                            let first = chars.next();
                            if chars.next().is_none() {
                                first
                            } else {
                                // Ligatures such as "fi" keep their letters.
                                self.unicode.insert(code as u32, text.clone());
                                None
                            }
                        });
                    }
                    code += 1;
                }
                _ => {}
            }
        }
        self.simple = Some(table);
    }

    /// Reads a CMap: its code space always, and its mappings to Unicode when it is
    /// a ToUnicode map.
    fn read_cmap(&mut self, data: &[u8], to_unicode: bool, budget: &mut usize) {
        let mut parser = Parser::new(data, 0);
        let mut operands = Vec::new();
        let mut ranges = Vec::new();
        // Each range can name 65536 codes; a map never needs more than a few such.
        let start = MAX_MAP_ENTRIES.min(*budget);
        let mut entries = start;
        while let Some(object) = parser.object() {
            let Object::Operator(operator) = object else {
                if operands.len() < 100_000 {
                    operands.push(object);
                }
                continue;
            };
            match operator.as_slice() {
                b"endcodespacerange" => {
                    for pair in operands.chunks(2) {
                        // Real maps have a handful; each code shown is looked up in
                        // them all.
                        if let [Object::String(first), Object::String(last)] = pair
                            && !first.is_empty()
                            && ranges.len() < 256
                        {
                            ranges.push((first.len().min(4), code(first), code(last)));
                        }
                    }
                }
                b"endbfchar" if to_unicode => {
                    for pair in operands.chunks(2).take(entries) {
                        entries -= 1;
                        if let [Object::String(source), target] = pair
                            && let Some(text) = target_text(target)
                        {
                            self.unicode.insert(code(source), text);
                        }
                    }
                }
                b"endbfrange" if to_unicode => {
                    for triple in operands.chunks(3) {
                        let [Object::String(first), Object::String(last), target] = triple else {
                            continue;
                        };
                        let (first, last) = (code(first), code(last));
                        if last < first || last - first > 65535 {
                            continue;
                        }
                        let count = (last - first) as usize + 1;
                        if count > entries {
                            break;
                        }
                        entries -= count;
                        match target {
                            Object::String(start) => {
                                let units = utf16_units(start);
                                for (offset, code) in (first..=last).enumerate() {
                                    let mut units = units.clone();
                                    if let Some(unit) = units.last_mut() {
                                        *unit = unit.wrapping_add(offset as u16);
                                    }
                                    self.unicode.insert(code, String::from_utf16_lossy(&units));
                                }
                            }
                            Object::Array(targets) => {
                                for (code, target) in (first..=last).zip(targets) {
                                    if let Some(text) = target_text(target) {
                                        self.unicode.insert(code, text);
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            operands.clear();
        }
        *budget -= start - entries;
        // A ToUnicode map's code space is no guide to a composite font's codes, which
        // its encoding decides; only an embedded encoding CMap sets them.
        if !to_unicode && !ranges.is_empty() {
            ranges.sort_by_key(|&(length, ..)| length);
            self.ranges = ranges;
        }
    }

    /// The codes in a shown string, each with its length in bytes.
    pub(super) fn codes(&self, bytes: &[u8]) -> Vec<(u32, usize)> {
        let mut codes = Vec::new();
        let mut at = 0;
        while at < bytes.len() {
            let rest = &bytes[at..];
            let length = self
                .ranges
                .iter()
                .find(|&&(length, first, last)| {
                    rest.len() >= length && (first..=last).contains(&code(&rest[..length]))
                })
                .map_or(self.length, |&(length, ..)| length)
                .clamp(1, rest.len());
            codes.push((code(&rest[..length]), length));
            at += length;
        }
        codes
    }

    /// Appends the text for `code`; false when the font gives none.
    pub(super) fn push_text(&self, code: u32, out: &mut String) -> bool {
        if let Some(text) = self.unicode.get(&code) {
            out.push_str(text);
            return true;
        }
        if self.utf16 {
            return char::from_u32(code).map(|c| out.push(c)).is_some();
        }
        if let Some(charset) = self.charset {
            let mut decoded = self.decoded.borrow_mut();
            let text = decoded.entry(code).or_insert_with(|| {
                let bytes = code.to_be_bytes();
                let bytes = if code > 0xff {
                    &bytes[2..]
                } else {
                    &bytes[3..]
                };
                crate::platform::encoding::decode_labeled(bytes, charset)
                    .filter(|text| !text.is_empty())
                    .filter(|text| !text.chars().any(|c| c == '\u{fffd}' || c.is_control()))
            });
            return text.as_deref().map(|text| out.push_str(text)).is_some();
        }
        match self
            .simple
            .as_ref()
            .and_then(|table| table.get(code as usize))
        {
            Some(Some(c)) => {
                out.push(*c);
                true
            }
            _ => false,
        }
    }

    /// How far `code` moves the pen, in text space units at size 1.
    pub(super) fn width(&self, code: u32) -> f64 {
        self.widths
            .get(&code)
            .copied()
            .unwrap_or(self.default_width)
    }
}

/// The character set of a predefined CMap that reads codes as the bytes of a national
/// encoding rather than as CIDs or Unicode, as the converter labels it; `None` for
/// the ones it does not know, such as GB 12345, CNS 11643 and Johab.
fn charset(cmap: &str) -> Option<&'static str> {
    let cmap = cmap
        .strip_suffix("-H")
        .or_else(|| cmap.strip_suffix("-V"))
        .unwrap_or(cmap);
    Some(match cmap {
        "GB-EUC" | "GBpc-EUC" | "GBK-EUC" | "GBKp-EUC" | "GBK2K" => "gb18030",
        "B5pc" | "ETen-B5" | "ETenms-B5" | "HKscs-B5" | "HKdla-B5" | "HKdlb-B5" | "HKgccs-B5"
        | "HKm314-B5" | "HKm471-B5" => "big5",
        "EUC" => "euc-jp",
        "KSC-EUC" | "KSCpc-EUC" | "KSCms-UHC" | "KSCms-UHC-HW" => "cp949",
        _ if cmap.ends_with("RKSJ") => "cp932",
        _ => return None,
    })
}

/// A glyph stands for a few characters at most (a ligature, a combined letter); a
/// longer target is cut so one code shown many times cannot fill memory.
const MAX_GLYPH_UNITS: usize = 32;

fn utf16_units(bytes: &[u8]) -> Vec<u16> {
    if bytes.len() == 1 {
        return vec![u16::from(bytes[0])];
    }
    bytes[..bytes.len().min(MAX_GLYPH_UNITS * 2)]
        .chunks(2)
        .map(|pair| u16::from(pair[0]) << 8 | u16::from(*pair.get(1).unwrap_or(&0)))
        .collect()
}

fn target_text(target: &Object) -> Option<String> {
    match target {
        Object::String(bytes) => Some(String::from_utf16_lossy(&utf16_units(bytes))),
        Object::Name(name) => glyph(name),
        _ => None,
    }
}

/// The text a glyph name stands for: `a`, `uni4E2D`, `u1F600` or a common name.
fn glyph(name: &[u8]) -> Option<String> {
    let name = std::str::from_utf8(name).ok()?;
    let name = name.split('.').next().unwrap_or(name);
    if name.len() == 1 && name.as_bytes()[0].is_ascii_alphanumeric() {
        return Some(name.into());
    }
    if let Some(hex) = name.strip_prefix("uni")
        && hex.len() >= 4
        && hex.len() % 4 == 0
        && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        let units: Vec<u16> = hex
            .as_bytes()
            .chunks(4)
            .filter_map(|unit| u16::from_str_radix(std::str::from_utf8(unit).ok()?, 16).ok())
            .collect();
        return Some(String::from_utf16_lossy(&units));
    }
    if let Some(hex) = name.strip_prefix('u')
        && (4..=6).contains(&hex.len())
        && let Ok(value) = u32::from_str_radix(hex, 16)
    {
        return char::from_u32(value).map(String::from);
    }
    let text = match name {
        "space" | "nbspace" | "nonbreakingspace" => " ",
        "exclam" => "!",
        "quotedbl" => "\"",
        "numbersign" => "#",
        "dollar" => "$",
        "percent" => "%",
        "ampersand" => "&",
        "quotesingle" => "'",
        "quoteright" => "\u{2019}",
        "quoteleft" => "\u{2018}",
        "quotedblleft" => "\u{201c}",
        "quotedblright" => "\u{201d}",
        "quotesinglbase" => "\u{201a}",
        "quotedblbase" => "\u{201e}",
        "parenleft" => "(",
        "parenright" => ")",
        "asterisk" => "*",
        "plus" => "+",
        "comma" => ",",
        "hyphen" | "sfthyphen" => "-",
        "period" => ".",
        "slash" => "/",
        "zero" => "0",
        "one" => "1",
        "two" => "2",
        "three" => "3",
        "four" => "4",
        "five" => "5",
        "six" => "6",
        "seven" => "7",
        "eight" => "8",
        "nine" => "9",
        "colon" => ":",
        "semicolon" => ";",
        "less" => "<",
        "equal" => "=",
        "greater" => ">",
        "question" => "?",
        "at" => "@",
        "bracketleft" => "[",
        "backslash" => "\\",
        "bracketright" => "]",
        "asciicircum" => "^",
        "underscore" => "_",
        "grave" => "`",
        "braceleft" => "{",
        "bar" => "|",
        "braceright" => "}",
        "asciitilde" => "~",
        "bullet" => "\u{2022}",
        "endash" => "\u{2013}",
        "emdash" => "\u{2014}",
        "ellipsis" => "\u{2026}",
        "fi" => "fi",
        "fl" => "fl",
        "ff" => "ff",
        "ffi" => "ffi",
        "ffl" => "ffl",
        "dagger" => "\u{2020}",
        "daggerdbl" => "\u{2021}",
        "trademark" => "\u{2122}",
        "copyright" => "\u{a9}",
        "registered" => "\u{ae}",
        "degree" => "\u{b0}",
        "section" => "\u{a7}",
        "paragraph" => "\u{b6}",
        "periodcentered" => "\u{b7}",
        "minus" => "\u{2212}",
        "multiply" => "\u{d7}",
        "divide" => "\u{f7}",
        "Euro" => "\u{20ac}",
        "sterling" => "\u{a3}",
        "yen" => "\u{a5}",
        "cent" => "\u{a2}",
        "plusminus" => "\u{b1}",
        "germandbls" => "\u{df}",
        "ae" => "\u{e6}",
        "AE" => "\u{c6}",
        "oe" => "\u{153}",
        "OE" => "\u{152}",
        "oslash" => "\u{f8}",
        "Oslash" => "\u{d8}",
        "eth" => "\u{f0}",
        "Eth" => "\u{d0}",
        "thorn" => "\u{fe}",
        "Thorn" => "\u{de}",
        "dotlessi" => "\u{131}",
        "lslash" => "\u{142}",
        "Lslash" => "\u{141}",
        "exclamdown" => "\u{a1}",
        "questiondown" => "\u{bf}",
        "guillemotleft" => "\u{ab}",
        "guillemotright" => "\u{bb}",
        "guilsinglleft" => "\u{2039}",
        "guilsinglright" => "\u{203a}",
        "ordfeminine" => "\u{aa}",
        "ordmasculine" => "\u{ba}",
        "mu" => "\u{b5}",
        "florin" => "\u{192}",
        "perthousand" => "\u{2030}",
        "logicalnot" => "\u{ac}",
        "brokenbar" => "\u{a6}",
        "currency" => "\u{a4}",
        _ => return accented(name).map(String::from),
    };
    Some(text.into())
}

/// A letter with an accent by its glyph name, such as `eacute` or `Udieresis`.
fn accented(name: &str) -> Option<char> {
    const ACCENTS: [(&str, &str); 8] = [
        ("grave", "AÀEÈIÌOÒUÙaàeèiìoòuù"),
        ("acute", "AÁEÉIÍOÓUÚYÝaáeéiíoóuúyýCĆcćNŃnńSŚsśZŹzź"),
        ("circumflex", "AÂEÊIÎOÔUÛaâeêiîoôuû"),
        ("tilde", "AÃNÑOÕaãnñoõ"),
        ("dieresis", "AÄEËIÏOÖUÜYŸaäeëiïoöuüyÿ"),
        ("ring", "AÅaåUŮuů"),
        ("cedilla", "CÇcçSŞsş"),
        ("caron", "SŠsšZŽzžCČcčEĚeěRŘrřNŇnňDĎdďTŤtť"),
    ];
    let mut chars = name.chars();
    let base = chars.next()?;
    let (_, letters) = ACCENTS
        .iter()
        .find(|(accent, _)| *accent == chars.as_str())?;
    let letters: Vec<char> = letters.chars().collect();
    letters
        .chunks(2)
        .find(|pair| pair[0] == base)
        .map(|pair| pair[1])
}

/// Windows-1252, which `WinAnsiEncoding` is, and the default for simple fonts here.
fn win_ansi(byte: u8) -> Option<char> {
    const HIGH: [char; 32] = [
        '€', '\0', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\0', 'Ž', '\0', '\0',
        '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\0', 'ž', 'Ÿ',
    ];
    match byte {
        b'\t' | b'\n' | b'\r' => Some(' '),
        0x20..=0x7e => Some(byte as char),
        0x80..=0x9f => Some(HIGH[usize::from(byte - 0x80)]).filter(|c| *c != '\0'),
        0xa0 => Some(' '),
        0xa1..=0xff => Some(byte as char),
        _ => None,
    }
}

/// Mac OS Roman from 0x80 on.
pub(super) const MAC_ROMAN: &str = "ÄÅÇÉÑÖÜáàâäãåçéèêëíìîïñóòôöõúùûü†°¢£§•¶ß®©™´¨≠ÆØ∞±≤≥¥µ∂∑∏π∫ªºΩæø\
                        ¿¡¬√ƒ≈∆«»… ÀÃÕŒœ–—“”‘’÷◊ÿŸ⁄€‹›ﬁﬂ‡·‚„‰ÂÊÁËÈÍÎÏÌÓÔ\u{f8ff}ÒÚÛÙıˆ˜¯˘˙˚¸˝˛ˇ";

fn mac_roman(byte: u8) -> Option<char> {
    match byte {
        0x80..=0xff => MAC_ROMAN.chars().nth(usize::from(byte - 0x80)),
        _ => win_ansi(byte),
    }
}
