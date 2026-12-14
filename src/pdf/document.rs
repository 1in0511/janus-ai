//! Finding a PDF's objects, streams and pages.

use super::{
    crypt::{Decryptor, Method, Standard},
    objects::{Dict, NULL, Object, Parser, ascii85, hex_stream, is_space},
};
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    io::Read,
};

/// Most bytes one stream may inflate to, and all streams together (filtered or not),
/// so a small file cannot expand without end.
const STREAM_BYTES: usize = 32 * 1024 * 1024;
const TOTAL_BYTES: usize = if cfg!(test) { 4 << 20 } else { 256 << 20 };
const MAX_PAGES: usize = 5000;

pub(super) struct Document {
    objects: HashMap<u32, Object>,
    /// Where each object read directly from the file starts, so a revision packed in
    /// a later object stream can replace it.
    offsets: HashMap<u32, usize>,
    /// Trailer dictionaries and cross-reference stream dictionaries, in file order.
    trailers: Vec<Dict>,
    decoded: Cell<usize>,
    /// Bytes streams may decode to in all, `TOTAL_BYTES` unless less is allowed.
    total: usize,
    /// A stream was left undecoded because the document's budget was spent.
    spent: Cell<bool>,
    /// Encrypted in a way that needs a password, or that this reader does not know.
    locked: bool,
    /// Encrypted at all, even if it opens without a password.
    protected: bool,
}

pub(super) struct Page<'d> {
    pub contents: &'d Object,
    pub resources: Option<&'d Dict>,
}

impl Document {
    /// Reads every `n g obj` in the file in order, so a later revision of an object
    /// replaces an earlier one and a damaged cross-reference table does not matter,
    /// then the objects packed in object streams.
    pub(super) fn parse(data: &[u8]) -> Self {
        Self::parse_within(data, TOTAL_BYTES)
    }

    /// [`Self::parse`] with streams decoding to `total` bytes at most in all.
    pub(super) fn parse_within(data: &[u8], total: usize) -> Self {
        let mut document = Self {
            objects: HashMap::new(),
            offsets: HashMap::new(),
            trailers: Vec::new(),
            decoded: Cell::new(0),
            total: total.min(TOTAL_BYTES),
            spent: Cell::new(false),
            locked: false,
            protected: false,
        };
        let mut generations = HashMap::new();
        let pattern = regex::bytes::Regex::new(
            r"(\d{1,10})[ \t\r\n\f\x00]+(\d{1,5})[ \t\r\n\f\x00]+obj\b|trailer\b",
        )
        .expect("valid pattern");
        let mut at = 0;
        // Where the object being read ends at the latest: a damaged one that never
        // closes stops there instead of swallowing the objects after it.
        let mut end = 0;
        while let Some(found) = pattern.captures_at(data, at) {
            let whole = found.get(0).expect("match");
            if end < whole.end() {
                end = find(&data[whole.end()..], b"endobj")
                    .map_or(data.len(), |offset| whole.end() + offset);
            }
            let mut parser = Parser::new(&data[..end], whole.end());
            let Some(number) = found.get(1) else {
                if let Some(Object::Dict(dict)) = parser.object() {
                    document.trailers.push(dict);
                }
                // The parser can stop one past the end, where a search may no longer start.
                at = parser.at.max(whole.end()).min(data.len());
                continue;
            };
            let number = std::str::from_utf8(number.as_bytes())
                .ok()
                .and_then(|number| number.parse().ok());
            let object = parser.object();
            let object = match object {
                Some(Object::Dict(dict)) => match stream(data, &mut parser, &dict) {
                    Some(raw) => Object::Stream(dict, raw),
                    None => Object::Dict(dict),
                },
                Some(object) => object,
                None => Object::Null,
            };
            if let Object::Stream(dict, _) = &object
                && dict.get(b"Type".as_slice()).and_then(Object::name) == Some(b"XRef")
            {
                document.trailers.push(dict.clone());
            }
            if let Some(number) = number {
                let generation = found
                    .get(2)
                    .and_then(|digits| std::str::from_utf8(digits.as_bytes()).ok())
                    .and_then(|digits| digits.parse().ok())
                    .unwrap_or(0u16);
                document.objects.insert(number, object);
                document.offsets.insert(number, whole.start());
                generations.insert(number, generation);
            }
            at = parser.at.max(whole.end()).min(data.len());
        }
        document.decrypt(&generations);
        document.unpack_object_streams();
        document
    }

    /// Decrypts the streams of a file that opens without a password; one that needs a
    /// password, or another security handler, is marked locked.
    fn decrypt(&mut self, generations: &HashMap<u32, u16>) {
        let Some(trailer) = self
            .trailers
            .iter()
            .rev()
            .find(|trailer| trailer.contains_key(b"Encrypt".as_slice()))
        else {
            return;
        };
        self.protected = true;
        let id = match self.get(trailer, b"ID").array().and_then(|ids| ids.first()) {
            Some(Object::String(id)) => id.clone(),
            _ => Vec::new(),
        };
        let encryption = self
            .get(trailer, b"Encrypt")
            .dict()
            .cloned()
            .unwrap_or_default();
        let Some(decryptor) = self.decryptor(&encryption, &id) else {
            self.locked = true;
            return;
        };
        let encrypt_metadata = self.get(&encryption, b"EncryptMetadata") != &Object::Bool(false);
        let dictionary = match trailer.get(b"Encrypt".as_slice()) {
            Some(Object::Ref(number)) => Some(*number),
            _ => None,
        };
        for (number, object) in &mut self.objects {
            let generation = generations.get(number).copied().unwrap_or(0);
            // The strings of other objects are encrypted too, as the names and values
            // of a form's fields; those packed in object streams are not, nor the
            // encryption dictionary's own.
            let Object::Stream(dict, raw) = object else {
                if Some(*number) != dictionary {
                    decrypt_strings(
                        object,
                        &|bytes| decryptor.string(*number, generation, bytes),
                        0,
                    );
                }
                continue;
            };
            let kind = dict.get(b"Type".as_slice()).and_then(Object::name);
            // Cross-reference streams are never encrypted, nor metadata the dictionary
            // leaves in the clear; pictures, most of a scan's bytes, are never read.
            if kind == Some(b"XRef")
                || kind == Some(b"Metadata") && !encrypt_metadata
                || dict.get(b"Subtype".as_slice()).and_then(Object::name) == Some(b"Image")
            {
                continue;
            }
            *raw = decryptor.stream(*number, generation, raw);
        }
    }

    /// `plain` encrypted as a string of object `number` is in this file, which must
    /// open without a password: RC4 is its own inverse.
    #[cfg(test)]
    pub(super) fn encrypted_string(data: &[u8], number: u32, plain: &[u8]) -> Vec<u8> {
        let document = Self::parse(data);
        let trailer = document
            .trailers
            .iter()
            .rev()
            .find(|trailer| trailer.contains_key(b"Encrypt".as_slice()))
            .unwrap();
        let id = match document
            .get(trailer, b"ID")
            .array()
            .and_then(|ids| ids.first())
        {
            Some(Object::String(id)) => id.clone(),
            _ => Vec::new(),
        };
        let encryption = document.get(trailer, b"Encrypt").dict().unwrap();
        document
            .decryptor(encryption, &id)
            .unwrap()
            .string(number, 0, plain)
    }

    fn decryptor(&self, encryption: &Dict, id: &[u8]) -> Option<Decryptor> {
        if self.get(encryption, b"Filter").name() != Some(b"Standard") {
            return None;
        }
        let number = |key: &[u8]| self.number(encryption, key);
        let string = |key: &[u8]| match self.get(encryption, key) {
            Object::String(bytes) => bytes.as_slice(),
            _ => &[],
        };
        let version = number(b"V").unwrap_or(0.0) as u32;
        // Version 4 and later name a crypt filter for streams, whose method says how
        // they are encrypted; earlier ones use RC4.
        // Their key length is the crypt filter's, in bytes or bits, often left out of the
        // dictionary itself; 128 bits when neither says.
        let mut length = number(b"Length");
        let streams = if version >= 4 {
            let filter = self.get(encryption, b"StmF").name().unwrap_or(b"Identity");
            let crypt = self
                .get(encryption, b"CF")
                .dict()
                .map(|filters| self.get(filters, filter))
                .and_then(Object::dict);
            let method = crypt.and_then(|crypt| self.get(crypt, b"CFM").name());
            let bits = crypt
                .and_then(|crypt| self.number(crypt, b"Length"))
                .map(|length| if length < 40.0 { length * 8.0 } else { length });
            length = bits.or(length).or(Some(128.0));
            match (filter, method) {
                (b"Identity", _) | (_, Some(b"None")) => Method::Identity,
                (_, Some(b"V2")) => Method::Rc4,
                (_, Some(b"AESV2")) => {
                    // AES-128 takes a 16-byte key, whatever the dictionary says.
                    length = Some(128.0);
                    Method::Aes128
                }
                (_, Some(b"AESV3")) => Method::Aes256,
                _ => return None,
            }
        } else {
            Method::Rc4
        };
        // Strings have a crypt filter of their own; one this reader does not know leaves
        // them as they are.
        let strings = if version >= 4 {
            let filter = self.get(encryption, b"StrF").name().unwrap_or(b"Identity");
            let method = self
                .get(encryption, b"CF")
                .dict()
                .map(|filters| self.get(filters, filter))
                .and_then(Object::dict)
                .and_then(|crypt| self.get(crypt, b"CFM").name());
            match (filter, method) {
                (b"Identity", _) => Method::Identity,
                (_, Some(b"V2")) => Method::Rc4,
                (_, Some(b"AESV2")) => Method::Aes128,
                (_, Some(b"AESV3")) => Method::Aes256,
                _ => Method::Identity,
            }
        } else {
            Method::Rc4
        };
        Decryptor::open(&Standard {
            version,
            revision: number(b"R").unwrap_or(0.0) as u32,
            length: length.unwrap_or(40.0) as usize,
            owner: string(b"O"),
            user: string(b"U"),
            user_key: string(b"UE"),
            permissions: number(b"P").unwrap_or(0.0) as i64 as i32,
            encrypt_metadata: self.get(encryption, b"EncryptMetadata") != &Object::Bool(false),
            id,
            streams,
            strings,
        })
    }

    /// Objects packed in object streams, in file order: an object stream written by a
    /// later save replaces what an earlier part of the file says, and the reverse.
    fn unpack_object_streams(&mut self) {
        let mut containers: Vec<(usize, Dict, Vec<u8>)> = self
            .objects
            .iter()
            .filter_map(|(number, object)| match object {
                Object::Stream(dict, raw)
                    if dict.get(b"Type".as_slice()).and_then(Object::name) == Some(b"ObjStm") =>
                {
                    Some((self.offsets[number], dict.clone(), raw.clone()))
                }
                _ => None,
            })
            .collect();
        containers.sort_by_key(|(offset, ..)| *offset);
        for (container, dict, raw) in containers {
            let Some(data) = self.decode(&dict, &raw) else {
                continue;
            };
            let count = self.number(&dict, b"N").unwrap_or(0.0).clamp(0.0, 1e6) as usize;
            let first = self.number(&dict, b"First").unwrap_or(0.0).max(0.0) as usize;
            let mut parser = Parser::new(&data, 0);
            let mut entries = Vec::new();
            for _ in 0..count {
                match (parser.object(), parser.object()) {
                    (Some(Object::Number(number)), Some(Object::Number(offset))) => {
                        entries.push((number as u32, offset.max(0.0) as usize));
                    }
                    _ => break,
                }
            }
            // Each object is read up to where the next begins, and each place once:
            // offsets that repeat would have the same bytes parsed and kept over and over,
            // as many times as the header names, from a stream of a few kilobytes.
            entries.sort_by_key(|&(_, offset)| offset);
            entries.dedup_by_key(|(_, offset)| *offset);
            let starts: Vec<usize> = entries
                .iter()
                .map(|&(_, offset)| first.saturating_add(offset))
                .collect();
            for (index, &(number, _)) in entries.iter().enumerate() {
                if self.offsets.get(&number).is_some_and(|&at| at > container) {
                    continue;
                }
                let start = starts[index];
                let end = starts
                    .get(index + 1)
                    .map_or(data.len(), |&next| next.min(data.len()));
                if start >= end {
                    continue;
                }
                let mut parser = Parser::new(&data[..end], start);
                if let Some(object) = parser.object() {
                    self.objects.insert(number, object);
                    self.offsets.insert(number, container);
                }
            }
        }
    }

    /// Whether the file is encrypted in a way that needs a password to open.
    pub(super) fn encrypted(&self) -> bool {
        self.locked
    }

    /// Whether the file is encrypted, even if it opens without a password.
    pub(super) fn protected(&self) -> bool {
        self.protected
    }

    /// Follows references, to `Null` for one that names no object.
    pub(super) fn resolve<'a>(&'a self, mut object: &'a Object) -> &'a Object {
        for _ in 0..16 {
            match object {
                Object::Ref(number) => object = self.objects.get(number).unwrap_or(&NULL),
                _ => return object,
            }
        }
        &NULL
    }

    pub(super) fn get<'a>(&'a self, dict: &'a Dict, key: &[u8]) -> &'a Object {
        self.resolve(dict.get(key).unwrap_or(&NULL))
    }

    pub(super) fn number(&self, dict: &Dict, key: &[u8]) -> Option<f64> {
        self.get(dict, key).number()
    }

    /// A stream's bytes once its filters are undone; `None` for filters that never
    /// hold text (images) or data that runs past the limits.
    pub(super) fn decode(&self, dict: &Dict, raw: &[u8]) -> Option<Vec<u8>> {
        let filters: Vec<&[u8]> = match self.get(dict, b"Filter") {
            Object::Name(name) => vec![name],
            Object::Array(items) => items
                .iter()
                .filter_map(|item| self.resolve(item).name())
                .collect(),
            _ => Vec::new(),
        };
        let budget = self.total.saturating_sub(self.decoded.get());
        if budget == 0 {
            self.spent.set(true);
            return None;
        }
        let mut data = raw[..raw.len().min(budget)].to_vec();
        for filter in filters {
            data = match filter {
                b"FlateDecode" | b"Fl" => inflate(&data, budget.min(STREAM_BYTES)),
                b"ASCIIHexDecode" | b"AHx" => hex_stream(&data),
                b"ASCII85Decode" | b"A85" => ascii85(&data),
                b"LZWDecode" | b"LZW" => lzw(&data, budget.min(STREAM_BYTES)),
                // Only the identity crypt filter is met past decryption.
                b"Crypt" => data,
                _ => return None,
            };
        }
        if data.len() >= budget {
            self.spent.set(true);
        }
        self.decoded.set(self.decoded.get() + data.len());
        Some(data)
    }

    /// Bytes the streams decoded so far came to.
    pub(super) fn decoded(&self) -> usize {
        self.decoded.get()
    }

    /// Whether streams were left undecoded once the document's budget was spent, so
    /// that later pages show less than they hold.
    pub(super) fn spent(&self) -> bool {
        self.spent.get()
    }

    /// The document's catalog: the trailer's root, or the object that says it is one.
    fn catalog(&self) -> Option<&Dict> {
        self.trailers
            .iter()
            .rev()
            .map(|trailer| self.get(trailer, b"Root"))
            .find(|root| root.dict().is_some())
            .or_else(|| {
                self.objects.values().find(|object| {
                    object
                        .dict()
                        .is_some_and(|dict| self.get(dict, b"Type").name() == Some(b"Catalog"))
                })
            })
            .and_then(Object::dict)
    }

    /// The filled-in fields of the document's form, by their full names: what was
    /// typed or chosen in them is kept apart from the page's own drawing.
    pub(super) fn form_fields(&self) -> Vec<(String, String)> {
        let mut fields = Vec::new();
        let Some(form) = self
            .catalog()
            .and_then(|catalog| self.get(catalog, b"AcroForm").dict())
        else {
            return fields;
        };
        let mut seen = HashSet::new();
        if let Some(roots) = self.get(form, b"Fields").array() {
            for root in roots {
                self.field(root, "", None, 0, &mut seen, &mut fields);
            }
        }
        fields
    }

    fn field(
        &self,
        node: &Object,
        parent: &str,
        inherited: Option<&Object>,
        depth: usize,
        seen: &mut HashSet<*const Object>,
        fields: &mut Vec<(String, String)>,
    ) {
        let node = self.resolve(node);
        let Some(dict) = node.dict() else {
            return;
        };
        if depth > 32 || fields.len() >= 10_000 || !seen.insert(std::ptr::from_ref(node)) {
            return;
        }
        let name = match self.get(dict, b"T") {
            Object::String(bytes) if parent.is_empty() => text_string(bytes),
            Object::String(bytes) => format!("{parent}.{}", text_string(bytes)),
            _ => parent.to_owned(),
        };
        // A value set on a field is its kids' too, as with radio buttons.
        let value = dict
            .get(b"V".as_slice())
            .map(|value| self.resolve(value))
            .or(inherited);
        let kids: Vec<&Object> = self
            .get(dict, b"Kids")
            .array()
            .unwrap_or_default()
            .iter()
            .filter(|kid| {
                self.resolve(kid)
                    .dict()
                    .is_some_and(|kid| kid.contains_key(b"T".as_slice()))
            })
            .collect();
        if kids.is_empty() {
            if let Some(shown) = value.and_then(|value| self.field_value(value))
                && !name.is_empty()
            {
                fields.push((name, shown));
            }
            return;
        }
        for kid in kids {
            self.field(kid, &name, value, depth + 1, seen, fields);
        }
    }

    /// A field's value as text: what was typed, the choices made, or the state of a
    /// box that is checked; nothing for one left empty or unchecked.
    fn field_value(&self, value: &Object) -> Option<String> {
        let shown = match value {
            Object::String(bytes) => text_string(bytes),
            Object::Name(name) if name.as_slice() != b"Off" => {
                String::from_utf8_lossy(name).into_owned()
            }
            Object::Array(items) => items
                .iter()
                .filter_map(|item| match self.resolve(item) {
                    Object::String(bytes) => Some(text_string(bytes)),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(", "),
            _ => return None,
        };
        let shown = shown.trim().to_owned();
        (!shown.is_empty()).then_some(shown)
    }

    /// The pages in order, each with the resources it uses or inherits.
    pub(super) fn pages(&self) -> Vec<Page<'_>> {
        let root = self.catalog();
        let mut pages = Vec::new();
        if let Some(root) = root {
            let mut seen = HashSet::new();
            self.walk(self.get(root, b"Pages"), None, 0, &mut seen, &mut pages);
        }
        if pages.is_empty() {
            let mut numbers: Vec<_> = self
                .objects
                .iter()
                .filter(|(_, object)| {
                    object
                        .dict()
                        .is_some_and(|dict| self.get(dict, b"Type").name() == Some(b"Page"))
                })
                .map(|(number, _)| *number)
                .collect();
            numbers.sort_unstable();
            for number in numbers.into_iter().take(MAX_PAGES) {
                if let Some(dict) = self.objects[&number].dict() {
                    pages.push(self.page(dict, None));
                }
            }
        }
        pages
    }

    fn walk<'d>(
        &'d self,
        node: &'d Object,
        inherited: Option<&'d Dict>,
        depth: usize,
        seen: &mut HashSet<*const Object>,
        pages: &mut Vec<Page<'d>>,
    ) {
        let Some(dict) = node.dict() else {
            return;
        };
        if depth > 64 || pages.len() >= MAX_PAGES || !seen.insert(node) {
            return;
        }
        let resources = self.get(dict, b"Resources").dict().or(inherited);
        match self.get(dict, b"Kids").array() {
            Some(kids) => {
                for kid in kids {
                    self.walk(self.resolve(kid), resources, depth + 1, seen, pages);
                }
            }
            None => pages.push(self.page(dict, resources)),
        }
    }

    fn page<'d>(&'d self, dict: &'d Dict, inherited: Option<&'d Dict>) -> Page<'d> {
        Page {
            contents: self.get(dict, b"Contents"),
            resources: self.get(dict, b"Resources").dict().or(inherited),
        }
    }

    /// The bytes of a page's content, its streams joined.
    pub(super) fn content(&self, contents: &Object) -> Vec<u8> {
        let streams: Vec<&Object> = match contents {
            Object::Array(items) => items.iter().map(|item| self.resolve(item)).collect(),
            other => vec![other],
        };
        let mut data = Vec::new();
        for stream in streams {
            if let Object::Stream(dict, raw) = stream
                && let Some(decoded) = self.decode(dict, raw)
            {
                data.extend_from_slice(&decoded);
                data.push(b'\n');
            }
        }
        data
    }
}

/// A stream's bytes after its dictionary: `/Length` long when that ends at
/// `endstream`, otherwise up to the next `endstream`.
fn stream(data: &[u8], parser: &mut Parser, dict: &Dict) -> Option<Vec<u8>> {
    parser.skip_space();
    let rest = data.get(parser.at..)?;
    if !rest.starts_with(b"stream") {
        return None;
    }
    let mut start = parser.at + 6;
    if data.get(start) == Some(&b'\r') {
        start += 1;
    }
    if data.get(start) == Some(&b'\n') {
        start += 1;
    }
    let declared = dict
        .get(b"Length".as_slice())
        .and_then(Object::number)
        .filter(|length| *length >= 0.0)
        .map(|length| start.saturating_add(length as usize))
        .filter(|&end| {
            let mut at = end;
            while data.get(at).is_some_and(|&byte| is_space(byte)) {
                at += 1;
            }
            data.get(at..)
                .is_some_and(|rest| rest.starts_with(b"endstream"))
        });
    let end = match declared {
        Some(end) => end,
        None => {
            let found = find(&data[start.min(data.len())..], b"endstream")
                .map_or(data.len(), |offset| start + offset);
            let mut end = found;
            if end > start && data[end - 1] == b'\n' {
                end -= 1;
            }
            if end > start && data[end - 1] == b'\r' {
                end -= 1;
            }
            end
        }
    };
    let end = end.clamp(start.min(data.len()), data.len());
    let raw = data[start.min(end)..end].to_vec();
    parser.at = find(&data[end..], b"endstream").map_or(data.len(), |offset| end + offset + 9);
    Some(raw)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Zlib (or, failing that, raw deflate) data, keeping what came out before any error.
/// LZW as PDF writes it (ISO 32000-1, 7.4.4), at most `limit` bytes: codes of 9 to 12
/// bits, most significant bit first, 256 clearing the table and 257 ending the data,
/// and each code length taken one code early, as older PDF writers all do.
pub(super) fn lzw(data: &[u8], limit: usize) -> Vec<u8> {
    const CLEAR: usize = 256;
    const END: usize = 257;
    let fresh = || -> Vec<Vec<u8>> {
        (0..=255u8)
            .map(|byte| vec![byte])
            .chain([Vec::new(), Vec::new()])
            .collect()
    };
    let mut table = fresh();
    let mut out = Vec::new();
    let (mut buffer, mut bits, mut width) = (0u32, 0u32, 9u32);
    let mut previous: Option<Vec<u8>> = None;
    for &byte in data {
        buffer = (buffer << 8) | u32::from(byte);
        bits += 8;
        while bits >= width {
            let code = ((buffer >> (bits - width)) & ((1 << width) - 1)) as usize;
            bits -= width;
            buffer &= (1 << bits) - 1;
            if code == CLEAR {
                table = fresh();
                width = 9;
                previous = None;
                continue;
            }
            if code == END {
                return out;
            }
            let entry = match (table.get(code), &previous) {
                (Some(entry), _) => entry.clone(),
                // The code being defined: the previous string and its own first byte.
                (None, Some(previous)) if code == table.len() => {
                    let mut entry = previous.clone();
                    entry.push(previous[0]);
                    entry
                }
                _ => return out,
            };
            out.extend_from_slice(&entry);
            if out.len() >= limit {
                out.truncate(limit);
                return out;
            }
            if let Some(mut grown) = previous.take()
                && table.len() < 4096
            {
                grown.push(entry[0]);
                table.push(grown);
            }
            previous = Some(entry);
            width = match table.len() + 1 {
                2048.. => 12,
                1024.. => 11,
                512.. => 10,
                _ => 9,
            };
        }
    }
    out
}

fn inflate(data: &[u8], limit: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let zlib = flate2::read::ZlibDecoder::new(data)
        .take(limit as u64)
        .read_to_end(&mut out);
    if zlib.is_err() && out.is_empty() {
        let _ = flate2::read::DeflateDecoder::new(data)
            .take(limit as u64)
            .read_to_end(&mut out);
    }
    out
}

/// A text string, as names and values of form fields are: UTF-16 or UTF-8 after a byte
/// order mark, and otherwise PDFDocEncoding, read as the Latin-1 it mostly is.
fn text_string(bytes: &[u8]) -> String {
    if let Some(units) = bytes.strip_prefix(&[0xfe, 0xff]) {
        let units: Vec<u16> = units
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_be_bytes(*pair))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if let Some(text) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        return String::from_utf8_lossy(text).into_owned();
    }
    bytes.iter().map(|&byte| char::from(byte)).collect()
}

/// Decrypts every string in `object`, however deep in its arrays and dictionaries.
fn decrypt_strings(object: &mut Object, decrypt: &dyn Fn(&[u8]) -> Vec<u8>, depth: usize) {
    match object {
        Object::String(bytes) => *bytes = decrypt(bytes),
        Object::Array(items) if depth < 64 => {
            for item in items {
                decrypt_strings(item, decrypt, depth + 1);
            }
        }
        Object::Dict(dict) if depth < 64 => {
            for value in dict.values_mut() {
                decrypt_strings(value, decrypt, depth + 1);
            }
        }
        _ => {}
    }
}
