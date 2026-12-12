//! PDF objects and the tokenizer shared by files, content streams and CMaps.

use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Object {
    Null,
    Bool(bool),
    Number(f64),
    Name(Vec<u8>),
    String(Vec<u8>),
    Array(Vec<Object>),
    Dict(Dict),
    /// A stream's dictionary and its bytes, still encoded.
    Stream(Dict, Vec<u8>),
    Ref(u32),
    /// A bare keyword: a content-stream operator, or one of a CMap's.
    Operator(Vec<u8>),
}

pub(super) type Dict = BTreeMap<Vec<u8>, Object>;

pub(super) static NULL: Object = Object::Null;

impl Object {
    pub(super) fn number(&self) -> Option<f64> {
        match self {
            Object::Number(number) if number.is_finite() => Some(*number),
            _ => None,
        }
    }

    pub(super) fn name(&self) -> Option<&[u8]> {
        match self {
            Object::Name(name) => Some(name),
            _ => None,
        }
    }

    pub(super) fn array(&self) -> Option<&[Object]> {
        match self {
            Object::Array(items) => Some(items),
            _ => None,
        }
    }

    /// A dictionary, or a stream's.
    pub(super) fn dict(&self) -> Option<&Dict> {
        match self {
            Object::Dict(dict) | Object::Stream(dict, _) => Some(dict),
            _ => None,
        }
    }
}

/// Nesting allowed in arrays and dictionaries, so a crafted file cannot exhaust the stack.
const DEPTH: usize = 64;

pub(super) fn is_space(byte: u8) -> bool {
    matches!(byte, b'\0' | b'\t' | b'\n' | b'\x0c' | b'\r' | b' ')
}

fn is_delimiter(byte: u8) -> bool {
    matches!(
        byte,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

fn is_regular(byte: u8) -> bool {
    !is_space(byte) && !is_delimiter(byte)
}

/// Big-endian value of up to four bytes, as character codes are read.
pub(super) fn code(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .rev()
        .take(4)
        .rev()
        .fold(0, |value, &byte| value << 8 | u32::from(byte))
}

pub(super) struct Parser<'a> {
    pub data: &'a [u8],
    pub at: usize,
}

impl<'a> Parser<'a> {
    pub(super) fn new(data: &'a [u8], at: usize) -> Self {
        Self { data, at }
    }

    pub(super) fn skip_space(&mut self) {
        while let Some(&byte) = self.data.get(self.at) {
            if is_space(byte) {
                self.at += 1;
            } else if byte == b'%' {
                while self
                    .data
                    .get(self.at)
                    .is_some_and(|&byte| byte != b'\n' && byte != b'\r')
                {
                    self.at += 1;
                }
            } else {
                break;
            }
        }
    }

    /// The next object, or `None` at the end. Anything not understood comes back as an
    /// operator, so every call moves on.
    pub(super) fn object(&mut self) -> Option<Object> {
        self.value(0)
    }

    fn value(&mut self, depth: usize) -> Option<Object> {
        if depth > DEPTH {
            return None;
        }
        self.skip_space();
        let byte = *self.data.get(self.at)?;
        Some(match byte {
            b'<' if self.data.get(self.at + 1) == Some(&b'<') => {
                self.at += 2;
                let mut dict = Dict::new();
                loop {
                    self.skip_space();
                    match self.data.get(self.at) {
                        None => break,
                        Some(b'>') => {
                            self.at += 2;
                            break;
                        }
                        _ => {}
                    }
                    let Object::Name(key) = self.value(depth + 1)? else {
                        continue;
                    };
                    let value = self.value(depth + 1)?;
                    dict.insert(key, value);
                }
                Object::Dict(dict)
            }
            b'<' => {
                self.at += 1;
                let mut digits = Vec::new();
                while let Some(&byte) = self.data.get(self.at) {
                    self.at += 1;
                    match byte {
                        b'>' => break,
                        byte if byte.is_ascii_hexdigit() => digits.push(byte),
                        _ => {}
                    }
                }
                Object::String(hex(&digits))
            }
            b'(' => Object::String(self.literal()),
            b'[' => {
                self.at += 1;
                let mut items = Vec::new();
                loop {
                    self.skip_space();
                    match self.data.get(self.at) {
                        None => break,
                        Some(b']') => {
                            self.at += 1;
                            break;
                        }
                        _ => items.push(self.value(depth + 1)?),
                    }
                }
                Object::Array(items)
            }
            b'/' => {
                self.at += 1;
                let start = self.at;
                while self.data.get(self.at).is_some_and(|&byte| is_regular(byte)) {
                    self.at += 1;
                }
                Object::Name(name(&self.data[start..self.at]))
            }
            b')' | b']' | b'}' | b'{' | b'>' => {
                self.at += 1;
                Object::Operator(vec![byte])
            }
            _ => self.keyword(),
        })
    }

    fn keyword(&mut self) -> Object {
        let start = self.at;
        while self.data.get(self.at).is_some_and(|&byte| is_regular(byte)) {
            self.at += 1;
        }
        let token = &self.data[start..self.at];
        if !token
            .iter()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'+' | b'-' | b'.'))
        {
            return match token {
                b"true" => Object::Bool(true),
                b"false" => Object::Bool(false),
                b"null" => Object::Null,
                _ => Object::Operator(token.to_vec()),
            };
        }
        let text = std::str::from_utf8(token).unwrap_or_default();
        let number = text.parse::<f64>().unwrap_or(0.0);
        if token.iter().all(u8::is_ascii_digit)
            && let Ok(object) = text.parse::<u32>()
            && let Some(after) = self.reference()
        {
            self.at = after;
            return Object::Ref(object);
        }
        Object::Number(number)
    }

    /// Where `<generation> R` after an object number ends, if that is what follows.
    fn reference(&self) -> Option<usize> {
        let mut at = self.at;
        let skip = |at: &mut usize| {
            while self.data.get(*at).is_some_and(|&byte| is_space(byte)) {
                *at += 1;
            }
        };
        skip(&mut at);
        let digits = at;
        while self.data.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
        if at == digits {
            return None;
        }
        skip(&mut at);
        (self.data.get(at) == Some(&b'R')
            && !self.data.get(at + 1).is_some_and(|&byte| is_regular(byte)))
        .then_some(at + 1)
    }

    fn literal(&mut self) -> Vec<u8> {
        self.at += 1;
        let mut out = Vec::new();
        let mut depth = 1;
        while let Some(&byte) = self.data.get(self.at) {
            self.at += 1;
            match byte {
                b'\\' => {
                    let Some(&escaped) = self.data.get(self.at) else {
                        break;
                    };
                    self.at += 1;
                    match escaped {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'\r' => {
                            if self.data.get(self.at) == Some(&b'\n') {
                                self.at += 1;
                            }
                        }
                        b'\n' => {}
                        b'0'..=b'7' => {
                            let mut value = u32::from(escaped - b'0');
                            for _ in 0..2 {
                                match self.data.get(self.at) {
                                    Some(&digit @ b'0'..=b'7') => {
                                        value = value * 8 + u32::from(digit - b'0');
                                        self.at += 1;
                                    }
                                    _ => break,
                                }
                            }
                            out.push(value as u8);
                        }
                        other => out.push(other),
                    }
                }
                b'(' => {
                    depth += 1;
                    out.push(byte);
                }
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    out.push(byte);
                }
                _ => out.push(byte),
            }
        }
        out
    }

    /// Skips an inline image's data, from just after its `ID` operator to past `EI`.
    pub(super) fn skip_inline_image(&mut self) {
        self.at += 1;
        while self.at + 1 < self.data.len() {
            if &self.data[self.at..self.at + 2] == b"EI"
                && self
                    .data
                    .get(self.at.wrapping_sub(1))
                    .is_some_and(|&b| is_space(b))
                && self.data.get(self.at + 2).is_none_or(|&b| !is_regular(b))
            {
                self.at += 2;
                return;
            }
            self.at += 1;
        }
        self.at = self.data.len();
    }
}

fn hex(digits: &[u8]) -> Vec<u8> {
    let value = |digit: u8| (digit as char).to_digit(16).unwrap_or(0) as u8;
    digits
        .chunks(2)
        .map(|pair| value(pair[0]) << 4 | pair.get(1).map_or(0, |&digit| value(digit)))
        .collect()
}

fn name(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut at = 0;
    while at < raw.len() {
        if raw[at] == b'#'
            && let Some(pair) = raw.get(at + 1..at + 3)
            && pair.iter().all(u8::is_ascii_hexdigit)
        {
            out.extend(hex(pair));
            at += 3;
        } else {
            out.push(raw[at]);
            at += 1;
        }
    }
    out
}

/// Bytes of an `ASCIIHexDecode` stream.
pub(super) fn hex_stream(data: &[u8]) -> Vec<u8> {
    let digits: Vec<u8> = data
        .iter()
        .copied()
        .take_while(|&byte| byte != b'>')
        .filter(u8::is_ascii_hexdigit)
        .collect();
    hex(&digits)
}

/// Bytes of an `ASCII85Decode` stream.
pub(super) fn ascii85(data: &[u8]) -> Vec<u8> {
    let value = |group: &[u8; 5]| {
        group
            .iter()
            .fold(0u64, |value, &digit| value * 85 + u64::from(digit)) as u32
    };
    let mut out = Vec::new();
    let mut group = [0u8; 5];
    let mut count = 0;
    for &byte in data {
        match byte {
            b'~' => break,
            b'z' if count == 0 => out.extend_from_slice(&[0; 4]),
            b'!'..=b'u' => {
                group[count] = byte - b'!';
                count += 1;
                if count == 5 {
                    out.extend_from_slice(&value(&group).to_be_bytes());
                    count = 0;
                }
            }
            _ => {}
        }
    }
    if count > 1 {
        group[count..].fill(84);
        out.extend_from_slice(&value(&group).to_be_bytes()[..count - 1]);
    }
    out
}
