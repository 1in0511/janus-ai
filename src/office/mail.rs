//! The text of email messages: `.eml` files, as mail programs save them (MIME), and
//! Outlook `.msg` files. Each gives its sender, recipients, date and subject, then its
//! text, then each attached file by name, with the text of those Janus reads.

use base64::Engine;
use std::collections::HashMap;

/// A message's headers, names in lower case, values decoded.
type Headers = Vec<(String, String)>;

/// How deep messages forwarded as attachments may nest.
const MAX_DEPTH: usize = 8;
/// How many parts a message may have before the rest are left out.
const MAX_PARTS: usize = 1000;

/// What a message holds, as it is read.
#[derive(Default)]
struct Mail {
    body: String,
    /// Each attached file's name and, where Janus reads it, its text.
    attachments: Vec<(String, Option<String>)>,
    parts: usize,
    /// The bytes of text read so far, attachments' included.
    held: usize,
}

/// Whether `data` starts as a message does: with headers a message has, perhaps after
/// the `From ` line of a mailbox file.
pub(super) fn message_like(data: &[u8]) -> bool {
    let (headers, _) = split(&data[..data.len().min(16 << 10)]);
    headers.iter().any(|(name, _)| {
        matches!(
            name.as_str(),
            "from" | "to" | "subject" | "date" | "message-id" | "received" | "mime-version"
        )
    })
}

/// The text of a MIME message, at most about `budget` bytes.
pub(super) fn eml(data: &[u8], budget: usize) -> Option<String> {
    if !message_like(data) {
        return None;
    }
    let (headers, body) = split(data);
    let mut mail = Mail::default();
    walk(&headers, body, 0, budget, &mut mail);
    Some(written(&summary(&headers), mail, budget))
}

/// The lines naming a message's sender, recipients, date and subject.
fn summary(headers: &Headers) -> String {
    let mut out = String::new();
    for (name, label) in [
        ("subject", "Subject"),
        ("from", "From"),
        ("to", "To"),
        ("cc", "Cc"),
        ("date", "Date"),
    ] {
        if let Some(value) = header(headers, name).filter(|value| !value.trim().is_empty()) {
            out.push_str(&format!("{label}: {}\n", value.trim()));
        }
    }
    out
}

/// A message written out: its summary, its text, and its attachments.
fn written(summary: &str, mail: Mail, budget: usize) -> String {
    let mut out = summary.to_owned();
    let body = mail.body.trim();
    if !body.is_empty() {
        out.push('\n');
        out.push_str(body);
        out.push('\n');
    }
    for (name, text) in mail.attachments {
        if out.len() > budget {
            break;
        }
        out.push_str(&format!("\n## Attachment: {name}\n"));
        match text {
            Some(text) => {
                out.push_str(text.trim_end());
                out.push('\n');
            }
            None => out.push_str("(not read)\n"),
        }
    }
    out
}

fn header<'a>(headers: &'a Headers, name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(found, _)| found == name)
        .map(|(_, value)| value.as_str())
}

/// A part's headers and its body, split at the first empty line.
fn split(data: &[u8]) -> (Headers, &[u8]) {
    let mut headers: Headers = Vec::new();
    // A mailbox file's `From address date` line, before the headers.
    let mut at = if data.starts_with(b"From ") {
        data.iter()
            .position(|&byte| byte == b'\n')
            .map_or(data.len(), |end| end + 1)
    } else {
        0
    };
    while at < data.len() {
        let start = at;
        let end = data[at..]
            .iter()
            .position(|&byte| byte == b'\n')
            .map_or(data.len(), |found| at + found);
        let line = &data[at..end];
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        at = (end + 1).min(data.len());
        if line.is_empty() {
            break;
        }
        let line = text_of(line, None);
        if line.starts_with([' ', '\t']) {
            if let Some((_, value)) = headers.last_mut() {
                value.push(' ');
                value.push_str(line.trim());
            }
            continue;
        }
        match line.split_once(':') {
            Some((name, value)) if !name.is_empty() && !name.contains(' ') => {
                headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
            }
            // A body that starts without headers, or right after them without the
            // empty line.
            _ if headers.is_empty() => return (headers, data),
            _ => {
                at = start;
                break;
            }
        }
    }
    for (_, value) in &mut headers {
        *value = words(value);
    }
    (headers, &data[at..])
}

/// Header text with its encoded words, `=?UTF-8?B?...?=` and the like, decoded; the
/// space between two encoded words is dropped.
fn words(value: &str) -> String {
    let mut out = String::new();
    let mut rest = value;
    let mut after_word = false;
    // The next `?=` in `value`, found once and kept until passed: a header of many `=?`
    // that never close is read in one pass, rather than to its end once for each.
    let mut closing: Option<(usize, Option<usize>)> = None;
    while let Some(start) = rest.find("=?") {
        let decoded = rest[start + 2..]
            .split_once('?')
            .and_then(|(charset, tail)| {
                let bytes = tail.as_bytes();
                if bytes.get(1) != Some(&b'?') || !b"BbQq".contains(bytes.first()?) {
                    return None;
                }
                let begin = value.len() - tail.len() + 2;
                let end = match closing {
                    Some((searched, found))
                        if searched <= begin && found.is_none_or(|end| end >= begin) =>
                    {
                        found
                    }
                    _ => {
                        let found = value[begin..].find("?=").map(|end| begin + end);
                        closing = Some((begin, found));
                        found
                    }
                }?;
                let encoded = &value[begin..end];
                let bytes = if bytes[0].eq_ignore_ascii_case(&b'b') {
                    base64(encoded.as_bytes())
                } else {
                    quoted_printable(encoded.replace('_', " ").as_bytes())
                };
                // RFC 2231 lets a language follow the charset.
                let charset = charset.split('*').next().unwrap_or(charset);
                Some((text_of(&bytes, Some(charset)), &value[end + 2..]))
            });
        match decoded {
            Some((text, tail)) => {
                let between = &rest[..start];
                if !(after_word && between.trim().is_empty()) {
                    out.push_str(between);
                }
                out.push_str(&text);
                rest = tail;
                after_word = true;
            }
            None => {
                out.push_str(&rest[..start + 2]);
                rest = &rest[start + 2..];
                after_word = false;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Bytes in `charset`, or, without one or with one the system cannot convert, in
/// UTF-8 or whatever legacy encoding they read best in.
fn text_of(bytes: &[u8], charset: Option<&str>) -> String {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_owned();
    }
    if let Some(text) =
        charset.and_then(|charset| crate::platform::encoding::decode_labeled(bytes, charset))
    {
        return text;
    }
    crate::platform::encoding::decode(bytes)
        .map(|(text, _)| text)
        .unwrap_or_else(|| String::from_utf8_lossy(bytes).into_owned())
}

fn base64(data: &[u8]) -> Vec<u8> {
    let clean: Vec<u8> = data
        .iter()
        .copied()
        .filter(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/'))
        .collect();
    let engine = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new()
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent)
            .with_decode_allow_trailing_bits(true),
    );
    // A last group of one character holds no whole byte.
    let usable = clean.len() - usize::from(clean.len() % 4 == 1);
    engine.decode(&clean[..usable]).unwrap_or_default()
}

fn quoted_printable(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut at = 0;
    while at < data.len() {
        let byte = data[at];
        if byte != b'=' {
            out.push(byte);
            at += 1;
            continue;
        }
        let rest = &data[at + 1..];
        let hex = |byte: u8| (byte as char).to_digit(16);
        match rest {
            [b'\r', b'\n', ..] => at += 3,
            [b'\n', ..] => at += 2,
            [high, low, ..] if hex(*high).is_some() && hex(*low).is_some() => {
                out.push((hex(*high).unwrap_or(0) * 16 + hex(*low).unwrap_or(0)) as u8);
                at += 3;
            }
            _ => {
                out.push(b'=');
                at += 1;
            }
        }
    }
    out
}

/// A header's value and its parameters, `type/subtype; name="value"`, names in lower
/// case, RFC 2231 parameters (`filename*=UTF-8''...`, in parts or not) decoded.
fn parameters(value: &str) -> (String, HashMap<String, String>) {
    let mut pieces = value.split(';');
    let main = pieces
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let mut plain = HashMap::new();
    let mut extended: Vec<(String, usize, bool, String)> = Vec::new();
    for piece in pieces {
        let Some((name, value)) = piece.split_once('=') else {
            continue;
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim().trim_matches('"').to_owned();
        let encoded = name.ends_with('*');
        let name = name.trim_end_matches('*');
        match name.split_once('*') {
            Some((base, index)) => {
                let index = index.parse().unwrap_or(0);
                extended.push((base.to_owned(), index, encoded, value));
            }
            None if encoded => extended.push((name.to_owned(), 0, true, value)),
            None => {
                plain.insert(name.to_owned(), value);
            }
        }
    }
    extended.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
    let mut joined: HashMap<String, (Option<String>, Vec<u8>)> = HashMap::new();
    for (name, _, encoded, value) in extended {
        let entry = joined.entry(name).or_default();
        let mut value = value.as_str();
        if encoded && entry.0.is_none() {
            // charset'language'text
            let mut parts = value.splitn(3, '\'');
            if let (Some(charset), Some(_), Some(text)) = (parts.next(), parts.next(), parts.next())
            {
                entry.0 = Some(charset.to_owned());
                value = text;
            }
        }
        if encoded {
            entry.1.extend(percent_decoded(value));
        } else {
            entry.1.extend_from_slice(value.as_bytes());
        }
    }
    for (name, (charset, bytes)) in joined {
        plain.insert(name, text_of(&bytes, charset.as_deref()));
    }
    (main, plain)
}

fn percent_decoded(value: &str) -> Vec<u8> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = |byte: u8| (byte as char).to_digit(16);
        match (bytes[at], bytes.get(at + 1), bytes.get(at + 2)) {
            (b'%', Some(&high), Some(&low)) if hex(high).is_some() && hex(low).is_some() => {
                out.push((hex(high).unwrap_or(0) * 16 + hex(low).unwrap_or(0)) as u8);
                at += 3;
            }
            (byte, ..) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    out
}

/// The parts of a multipart body, between the lines `--boundary`.
fn multipart<'a>(body: &'a [u8], boundary: &str) -> Vec<&'a [u8]> {
    let marker = format!("--{boundary}");
    let marker = marker.as_bytes();
    let mut starts = Vec::new();
    let mut at = 0;
    while at < body.len() {
        let end = body[at..]
            .iter()
            .position(|&byte| byte == b'\n')
            .map_or(body.len(), |found| at + found);
        let line = &body[at..end];
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.starts_with(marker) {
            let closing = line[marker.len()..].starts_with(b"--");
            starts.push((at, (end + 1).min(body.len()), closing));
            if closing {
                break;
            }
        }
        at = end + 1;
    }
    starts
        .windows(2)
        .filter(|pair| !pair[0].2)
        .map(|pair| {
            let part = &body[pair[0].1..pair[1].0];
            // The line break before a boundary belongs to the boundary.
            let part = part.strip_suffix(b"\n").unwrap_or(part);
            part.strip_suffix(b"\r").unwrap_or(part)
        })
        .chain(
            // A message cut short has no closing boundary: its last part runs to the end.
            starts
                .last()
                .filter(|last| !last.2)
                .map(|last| &body[last.1..]),
        )
        .collect()
}

/// Reads a part into `mail`: text into its body, files into its attachments.
fn walk(headers: &Headers, body: &[u8], depth: usize, budget: usize, mail: &mut Mail) {
    mail.parts += 1;
    if mail.parts > MAX_PARTS || depth > MAX_DEPTH || mail.held > budget {
        return;
    }
    let left = budget - mail.held;
    let (kind, parameters) = parameters(header(headers, "content-type").unwrap_or("text/plain"));
    let (disposition, disposition_parameters) =
        self::parameters(header(headers, "content-disposition").unwrap_or_default());
    let name = disposition_parameters
        .get("filename")
        .or_else(|| parameters.get("name"))
        .map(|name| words(name));
    if let Some(boundary) = parameters
        .get("boundary")
        .filter(|_| kind.starts_with("multipart/"))
    {
        let parts: Vec<(Headers, &[u8])> =
            multipart(body, boundary).into_iter().map(split).collect();
        if kind == "multipart/alternative" {
            // The plain text if there is some, else the richest.
            let plain = parts
                .iter()
                .find(|(headers, _)| parameters_of(headers).0 == "text/plain");
            if let Some((headers, body)) = plain.or_else(|| parts.last()) {
                walk(headers, body, depth + 1, budget, mail);
            }
            return;
        }
        for (headers, body) in &parts {
            walk(headers, body, depth + 1, budget, mail);
        }
        return;
    }
    let content = decoded(headers, body);
    let attached = disposition == "attachment";
    match kind.as_str() {
        "message/rfc822" | "message/global" => {
            let (inner, inner_body) = split(&content);
            let mut forwarded = Mail {
                parts: mail.parts,
                ..Mail::default()
            };
            walk(&inner, inner_body, depth + 1, left, &mut forwarded);
            mail.parts = forwarded.parts;
            let title = name.unwrap_or_else(|| {
                header(&inner, "subject")
                    .unwrap_or("message")
                    .trim()
                    .to_owned()
                    + ".eml"
            });
            let text = written(&summary(&inner), forwarded, left);
            mail.held += text.len();
            mail.attachments.push((title, Some(text)));
        }
        "text/plain" | "text/html" | "text/enriched" if !attached => {
            let text = text_of(&content, parameters.get("charset").map(String::as_str));
            let text = if kind == "text/html" {
                crate::workspace::tools::html_text(&text)
            } else {
                text
            };
            if !mail.body.is_empty() && !text.trim().is_empty() {
                mail.body.push_str("\n\n");
            }
            mail.held += text.len();
            mail.body.push_str(text.trim());
        }
        _ => {
            let name = name.unwrap_or_else(|| format!("part {}", mail.parts));
            let text = attachment_text(&name, &kind, &content, &parameters, left);
            mail.held += text.as_ref().map_or(0, String::len) + name.len();
            mail.attachments.push((name, text));
        }
    }
}

fn parameters_of(headers: &Headers) -> (String, HashMap<String, String>) {
    parameters(header(headers, "content-type").unwrap_or("text/plain"))
}

/// A part's body as its transfer encoding left it.
fn decoded(headers: &Headers, body: &[u8]) -> Vec<u8> {
    match header(headers, "content-transfer-encoding")
        .map(|value| value.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("base64") => base64(body),
        Some("quoted-printable") => quoted_printable(body),
        _ => body.to_vec(),
    }
}

/// The text of an attached file, where it is text, an Office file or a PDF.
fn attachment_text(
    name: &str,
    kind: &str,
    content: &[u8],
    parameters: &HashMap<String, String>,
    budget: usize,
) -> Option<String> {
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase());
    if let Some(office) = super::kind(name).filter(|office| office.holds(content)) {
        return super::text(office, content, budget).ok();
    }
    if extension.as_deref() == Some("pdf") || kind == "application/pdf" {
        return super::pdf(content, budget);
    }
    let texty = kind.starts_with("text/")
        || matches!(
            extension.as_deref(),
            Some("txt" | "csv" | "tsv" | "md" | "json" | "xml" | "html" | "htm" | "log")
        );
    if texty && !content.contains(&0) {
        let text = text_of(content, parameters.get("charset").map(String::as_str));
        let mut text =
            if kind == "text/html" || matches!(extension.as_deref(), Some("html" | "htm")) {
                crate::workspace::tools::html_text(&text)
            } else {
                text
            };
        if text.len() > budget {
            let mut cut = budget;
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            text.truncate(cut);
        }
        return Some(text);
    }
    None
}

/// The text of an Outlook message, at most about `budget` bytes.
pub(super) fn msg(data: &[u8], budget: usize) -> Option<String> {
    let file = super::compound::Compound::open(data)?;
    message(&file, "", budget, 0)
}

/// A property of the message or attachment at `path`, a string of either width, the
/// narrow ones in the message's code page `page`.
fn property(
    file: &super::compound::Compound,
    path: &str,
    id: &str,
    page: Option<&str>,
) -> Option<String> {
    let at = |kind: &str| {
        format!(
            "{path}{}__substg1.0_{id}{kind}",
            if path.is_empty() { "" } else { "/" }
        )
    };
    let text = match file.stream(&at("001F")) {
        Some(bytes) => {
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|unit| u16::from_le_bytes(*unit))
                .collect();
            String::from_utf16_lossy(&units)
        }
        None => text_of(&file.stream(&at("001E"))?, page),
    };
    let text = text.trim_end_matches('\0').trim().to_owned();
    (!text.is_empty()).then_some(text)
}

/// The fixed-size properties of the message at `path`: each value by its tag.
fn fixed(file: &super::compound::Compound, path: &str, top: bool) -> HashMap<u32, u64> {
    let name = if path.is_empty() {
        "__properties_version1.0".to_owned()
    } else {
        format!("{path}/__properties_version1.0")
    };
    let data = file.stream(&name).unwrap_or_default();
    let entries = data.get(if top { 32 } else { 24 }..).unwrap_or_default();
    entries
        .as_chunks::<16>()
        .0
        .iter()
        .map(|entry| {
            let tag = u32::from_le_bytes([entry[0], entry[1], entry[2], entry[3]]);
            let value = u64::from_le_bytes(entry[8..16].try_into().unwrap_or_default());
            (tag, value)
        })
        .collect()
}

/// The time a message was sent or delivered, as `2024-03-15 05:30 UTC`.
fn sent(fixed: &HashMap<u32, u64>) -> Option<String> {
    // PR_CLIENT_SUBMIT_TIME, else PR_MESSAGE_DELIVERY_TIME: 100 ns since 1601.
    let time = *fixed
        .get(&0x0039_0040)
        .or_else(|| fixed.get(&0x0e06_0040))?;
    let seconds = (time / 10_000_000).checked_sub(11_644_473_600)? as i64;
    let (days, rest) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    Some(format!(
        "{} {:02}:{:02} UTC",
        crate::domain::date::date(days),
        rest / 3600,
        rest % 3600 / 60
    ))
}

/// The message whose properties are at `path`, `""` for the file's own.
fn message(
    file: &super::compound::Compound,
    path: &str,
    budget: usize,
    depth: usize,
) -> Option<String> {
    let fixed = fixed(file, path, depth == 0);
    // PR_MESSAGE_CODEPAGE, else PR_INTERNET_CPID: the code page of narrow strings.
    let page = [0x3ffd_0003, 0x3fde_0003]
        .iter()
        .find_map(|tag| fixed.get(tag))
        .and_then(|&page| super::rtf::code_page(page as u32 as i64));
    let get = |id: &str| property(file, path, id, page);
    let sender = match (get("0C1A"), get("5D01").or_else(|| get("0C1F"))) {
        (Some(name), Some(address)) if address.contains('@') && name != address => {
            Some(format!("{name} <{address}>"))
        }
        (Some(name), _) => Some(name),
        (None, address) => address,
    };
    let mut headers: Headers = Vec::new();
    for (name, value) in [
        ("subject", get("0037")),
        ("from", sender),
        ("to", get("0E04")),
        ("cc", get("0E03")),
        ("date", sent(&fixed)),
    ] {
        if let Some(value) = value {
            headers.push((name.to_owned(), value));
        }
    }
    let at = |name: &str| {
        if path.is_empty() {
            name.to_owned()
        } else {
            format!("{path}/{name}")
        }
    };
    let mut body = match get("1000") {
        Some(body) => body,
        None => file
            .stream(&at("__substg1.0_10130102"))
            .map(|html| crate::workspace::tools::html_text(&text_of(&html, page)))
            .or_else(|| get("1013").map(|html| crate::workspace::tools::html_text(&html)))
            .unwrap_or_default(),
    };
    if body.len() > budget {
        let mut cut = budget;
        while !body.is_char_boundary(cut) {
            cut -= 1;
        }
        body.truncate(cut);
    }
    let mut mail = Mail {
        held: body.len(),
        body,
        ..Mail::default()
    };
    let mut attachments: Vec<&str> = file
        .storages(path)
        .into_iter()
        .filter(|storage| {
            storage
                .rsplit('/')
                .next()
                .is_some_and(|name| name.starts_with("__attach_version1.0_#"))
        })
        .collect();
    attachments.sort_unstable();
    for storage in attachments {
        if mail.held > budget || mail.attachments.len() >= MAX_PARTS {
            break;
        }
        let left = budget - mail.held;
        let name = property(file, storage, "3707", page)
            .or_else(|| property(file, storage, "3704", page))
            .or_else(|| property(file, storage, "3001", page))
            .unwrap_or_else(|| format!("attachment {}", mail.attachments.len() + 1));
        let embedded = format!("{storage}/__substg1.0_3701000D");
        let text = if file.has_storage(&embedded) {
            (depth < MAX_DEPTH)
                .then(|| message(file, &embedded, left, depth + 1))
                .flatten()
        } else {
            file.stream(&format!("{storage}/__substg1.0_37010102"))
                .and_then(|content| {
                    let kind = property(file, storage, "370E", page).unwrap_or_default();
                    attachment_text(
                        &name,
                        &kind.to_ascii_lowercase(),
                        &content,
                        &HashMap::new(),
                        left,
                    )
                })
        };
        mail.held += text.as_ref().map_or(0, String::len) + name.len();
        mail.attachments.push((name, text));
    }
    if headers.is_empty() && mail.body.is_empty() && mail.attachments.is_empty() {
        return None;
    }
    Some(written(&summary(&headers), mail, budget))
}
