//! The text of Excel 97–2003 workbooks (`.xls`), and of Excel 5 and 95 ones: the
//! compound file's `Workbook` (or `Book`) stream, a list of records, read sheet by sheet
//! as Excel's own rows and columns.

use super::compound::{Compound, u16_at, u32_at};
use super::dates::Dates;
use std::collections::{BTreeMap, HashMap};

/// Why a `.xls` file gives no text.
pub(super) enum Problem {
    Unreadable,
    Encrypted,
}

/// A record's type and its data.
struct Record<'a> {
    kind: u16,
    data: &'a [u8],
}

const BOF: u16 = 0x0809;
const EOF: u16 = 0x000a;
const CONTINUE: u16 = 0x003c;

/// The records of `stream` from `at`, up to one that runs past its end.
fn records(stream: &[u8], mut at: usize) -> impl Iterator<Item = Record<'_>> {
    std::iter::from_fn(move || {
        let kind = u16_at(stream, at)?;
        let length = usize::from(u16_at(stream, at + 2)?);
        let data = stream.get(at + 4..at + 4 + length)?;
        at += 4 + length;
        Some(Record { kind, data })
    })
}

/// How a workbook spells the text it keeps.
#[derive(Clone, Copy)]
struct Spelling {
    /// Excel 97 and later: Unicode strings with a flags byte.
    unicode: bool,
    /// For Excel 5 and 95, the code page of their one-byte strings.
    code_page: Option<&'static str>,
}

impl Spelling {
    fn bytes(self, bytes: &[u8]) -> String {
        match self.code_page {
            Some(label) => crate::platform::encoding::decode_labeled(bytes, label)
                .unwrap_or_else(|| latin1(bytes)),
            None => latin1(bytes),
        }
    }

    /// A string of `count` characters (or bytes, before Excel 97) at `at`, and where it
    /// ends; the flags byte that Excel 97 strings carry comes first.
    fn string(self, data: &[u8], count: usize, at: usize) -> Option<(String, usize)> {
        if !self.unicode {
            let bytes = data.get(at..at.checked_add(count)?.min(data.len()))?;
            return Some((self.bytes(bytes), at + bytes.len()));
        }
        let flags = *data.get(at)?;
        let mut at = at + 1;
        // Rich text runs and phonetic text, whose lengths come before the characters.
        let runs = if flags & 0x08 != 0 {
            let runs = usize::from(u16_at(data, at)?);
            at += 2;
            runs
        } else {
            0
        };
        let extra = if flags & 0x04 != 0 {
            let extra = u32_at(data, at)? as usize;
            at += 4;
            extra
        } else {
            0
        };
        let (text, end) = characters(data, at, count, flags & 0x01 != 0);
        Some((text, end.saturating_add(runs * 4).saturating_add(extra)))
    }
}

/// `count` characters at `at`, two bytes each when `wide`, as many as `data` holds.
fn characters(data: &[u8], at: usize, count: usize, wide: bool) -> (String, usize) {
    let at = at.min(data.len());
    let available = data.len() - at;
    if wide {
        let count = count.min(available / 2);
        let units: Vec<u16> = data[at..at + count * 2]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|unit| u16::from_le_bytes(*unit))
            .collect();
        (String::from_utf16_lossy(&units), at + count * 2)
    } else {
        let count = count.min(available);
        (latin1(&data[at..at + count]), at + count)
    }
}

/// One-byte characters of Excel 97 strings, Unicode with the high byte left out.
fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&byte| char::from(byte)).collect()
}

/// The shared strings of an Excel 97 workbook: its SST record and the CONTINUE records
/// after it, across which a string's characters may run, each part starting with the
/// flags byte that says how wide its characters are.
fn shared_strings(parts: &[&[u8]], budget: usize) -> Vec<String> {
    let mut strings = Vec::new();
    let Some(first) = parts.first() else {
        return strings;
    };
    let count = u32_at(first, 4).unwrap_or(0) as usize;
    let (mut part, mut at) = (0, 8);
    let mut held = 0;
    // Cells name strings from anywhere in the table, so it is read well past the text
    // the workbook gives, but not without end.
    while strings.len() < count && held <= budget.saturating_add(64 << 20) {
        if at >= parts[part].len() {
            part += 1;
            at = 0;
            if part >= parts.len() {
                break;
            }
        }
        let data = parts[part];
        let (Some(length), Some(&flags)) = (u16_at(data, at), data.get(at + 2)) else {
            break;
        };
        at += 3;
        let mut skip = 0;
        if flags & 0x08 != 0 {
            let Some(runs) = u16_at(data, at) else {
                break;
            };
            skip += usize::from(runs) * 4;
            at += 2;
        }
        if flags & 0x04 != 0 {
            let Some(extra) = u32_at(data, at) else {
                break;
            };
            skip += extra as usize;
            at += 4;
        }
        let mut wide = flags & 0x01 != 0;
        let mut needed = usize::from(length);
        let mut text = String::new();
        loop {
            let (more, end) = characters(parts[part], at, needed, wide);
            needed -= ((end - at.min(end)) >> usize::from(wide)).min(needed);
            text.push_str(&more);
            at = end;
            if needed == 0 {
                break;
            }
            part += 1;
            let Some(next) = parts.get(part) else {
                break;
            };
            wide = next.first().is_some_and(|flags| flags & 0x01 != 0);
            at = 1;
        }
        // The runs and phonetic text after the characters, which may run on too.
        while skip > 0 && part < parts.len() {
            let left = parts[part].len().saturating_sub(at);
            if skip <= left {
                at += skip;
                skip = 0;
            } else {
                skip -= left;
                part += 1;
                at = 0;
            }
        }
        held += text.len() + 24;
        strings.push(text);
        if part >= parts.len() {
            break;
        }
    }
    strings
}

/// The value of an RK number: a 30-bit integer or the top of a double, perhaps
/// a hundredth of it.
fn rk(value: u32) -> f64 {
    let number = if value & 0x02 != 0 {
        f64::from((value as i32) >> 2)
    } else {
        f64::from_bits(u64::from(value & 0xffff_fffc) << 32)
    };
    if value & 0x01 != 0 {
        number / 100.0
    } else {
        number
    }
}

/// A number as Excel shows it in General format, to 15 significant digits.
pub(super) fn number(value: f64) -> String {
    if !value.is_finite() {
        return "#NUM!".into();
    }
    if value.fract() == 0.0 && value.abs() < 1e15 {
        return format!("{}", value as i64);
    }
    let rounded: f64 = format!("{value:.14e}").parse().unwrap_or(value);
    format!("{rounded}")
}

/// The text of an error cell's code.
fn error(code: u8) -> &'static str {
    match code {
        0x00 => "#NULL!",
        0x07 => "#DIV/0!",
        0x0f => "#VALUE!",
        0x17 => "#REF!",
        0x1d => "#NAME?",
        0x24 => "#NUM!",
        0x2a => "#N/A",
        _ => "#ERROR!",
    }
}

/// The sheets of an Excel 97–2003 workbook as rows of cells, each sheet's rows numbered
/// as in Excel, at most about `budget` bytes.
pub(super) fn sheets(data: &[u8], budget: usize) -> Result<Vec<(String, super::Rows)>, Problem> {
    let file = Compound::open(data).ok_or(Problem::Unreadable)?;
    let stream = file
        .stream("Workbook")
        .or_else(|| file.stream("Book"))
        .ok_or(Problem::Unreadable)?;
    let mut globals = records(&stream, 0);
    let first = globals.next().ok_or(Problem::Unreadable)?;
    if first.kind != BOF {
        return Err(Problem::Unreadable);
    }
    let mut spelling = Spelling {
        unicode: u16_at(first.data, 0) == Some(0x0600),
        code_page: None,
    };
    let mut formats = HashMap::new();
    let mut styles = Vec::new();
    let mut from_1904 = false;
    let mut listed = Vec::new();
    let mut sst: Vec<&[u8]> = Vec::new();
    let mut in_sst = false;
    for record in globals {
        let data = record.data;
        if record.kind != CONTINUE {
            in_sst = false;
        }
        match record.kind {
            EOF => break,
            // A workbook saved with a password, every record after this one encrypted.
            0x002f => return Err(Problem::Encrypted),
            0x0042 if !spelling.unicode => {
                spelling.code_page =
                    u16_at(data, 0).and_then(|page| super::rtf::code_page(i64::from(page)));
            }
            0x0022 => from_1904 = u16_at(data, 0) == Some(1),
            // FORMAT: a number format's index and its code.
            0x041e => {
                let (Some(id), Some(code)) = (
                    u16_at(data, 0),
                    if spelling.unicode {
                        u16_at(data, 2)
                            .and_then(|count| spelling.string(data, usize::from(count), 4))
                    } else {
                        data.get(2)
                            .and_then(|&count| spelling.string(data, usize::from(count), 3))
                    },
                ) else {
                    continue;
                };
                formats.insert(u32::from(id), code.0);
            }
            // XF: a cell style, whose number format is its second word.
            0x00e0 => styles.push(u32::from(u16_at(data, 2).unwrap_or(0))),
            // BOUNDSHEET: where a sheet's records start, whether it is a worksheet, and
            // its name.
            0x0085 => {
                let (Some(start), Some(&kind), Some(&count)) =
                    (u32_at(data, 0), data.get(5), data.get(6))
                else {
                    continue;
                };
                if kind != 0 {
                    continue;
                }
                if let Some((name, _)) = spelling.string(data, usize::from(count), 7) {
                    listed.push((name, start as usize));
                }
            }
            0x00fc => {
                sst = vec![data];
                in_sst = true;
            }
            CONTINUE if in_sst => sst.push(data),
            _ => {}
        }
    }
    let strings = shared_strings(&sst, budget);
    let dates = Dates::new(&formats, styles, from_1904);
    let mut sheets = Vec::new();
    let mut held = 0;
    // The records the sheets may go through between them: sheets named over and over,
    // or starting at each other's records, would otherwise read the stream again each.
    let mut work = stream.len().saturating_mul(2);
    for (name, start) in listed {
        if held > budget {
            break;
        }
        let rows = sheet(
            &stream,
            start,
            spelling,
            &strings,
            &dates,
            budget - held,
            &mut work,
        );
        held += rows
            .iter()
            .map(|(_, cells)| cells.iter().map(|cell| cell.len() + 1).sum::<usize>() + 8)
            .sum::<usize>()
            + name.len();
        sheets.push((name, rows));
    }
    if sheets.is_empty() {
        return Err(Problem::Unreadable);
    }
    Ok(sheets)
}

/// The rows of the sheet whose records start at `start`, at most about `budget` bytes.
fn sheet(
    stream: &[u8],
    start: usize,
    spelling: Spelling,
    strings: &[String],
    dates: &Dates,
    budget: usize,
    work: &mut usize,
) -> super::Rows {
    let mut cells: BTreeMap<u16, BTreeMap<u16, String>> = BTreeMap::new();
    let mut held = 0;
    let mut put = |row: u16, column: u16, value: String| {
        if value.is_empty() || usize::from(column) >= super::MAX_COLUMNS {
            return true;
        }
        // The empty cells before it are written out too, a comma each.
        let row = cells.entry(row).or_default();
        let width = row
            .keys()
            .next_back()
            .map_or(0, |&last| usize::from(last) + 1);
        held += value.len() + 1 + usize::from(column).saturating_sub(width);
        row.insert(column, value);
        held <= budget
    };
    let shown = |style: Option<u16>, value: f64| {
        let text = number(value);
        dates.show(style.map(usize::from), &text).unwrap_or(text)
    };
    let mut records = records(stream, start);
    if records.next().is_none_or(|record| record.kind != BOF) {
        return Vec::new();
    }
    // The cell of a formula whose text result is in the STRING record that follows.
    let mut waiting: Option<(u16, u16)> = None;
    // Charts placed on the sheet, each its own BOF to EOF within the sheet's records.
    let mut depth = 0usize;
    for record in records {
        if *work < record.data.len() + 4 {
            break;
        }
        *work -= record.data.len() + 4;
        match record.kind {
            BOF => {
                depth += 1;
                continue;
            }
            EOF if depth > 0 => {
                depth -= 1;
                continue;
            }
            EOF => break,
            _ if depth > 0 => continue,
            _ => {}
        }
        let data = record.data;
        let (row, column, style) = (u16_at(data, 0), u16_at(data, 2), u16_at(data, 4));
        let place = row.zip(column);
        let more = match (record.kind, place) {
            // LABELSST: a shared string.
            (0x00fd, Some((row, column))) => {
                let text = u32_at(data, 6)
                    .and_then(|index| strings.get(index as usize))
                    .cloned()
                    .unwrap_or_default();
                put(row, column, text)
            }
            // NUMBER
            (0x0203, Some((row, column))) => match data.get(6..14) {
                Some(bytes) => put(
                    row,
                    column,
                    shown(
                        style,
                        f64::from_le_bytes(bytes.try_into().unwrap_or_default()),
                    ),
                ),
                None => true,
            },
            // RK: a number kept short.
            (0x027e, Some((row, column))) => match u32_at(data, 6) {
                Some(value) => put(row, column, shown(style, rk(value))),
                None => true,
            },
            // MULRK: numbers in a run of cells, each with its style.
            (0x00bd, Some((row, first))) => {
                let mut more = true;
                for (index, pair) in data[4..data.len().saturating_sub(2).max(4)]
                    .as_chunks::<6>()
                    .0
                    .iter()
                    .enumerate()
                {
                    let style = u16_at(pair, 0);
                    let value = rk(u32_at(pair, 2).unwrap_or(0));
                    let Some(column) = first.checked_add(index as u16) else {
                        break;
                    };
                    more = put(row, column, shown(style, value));
                    if !more {
                        break;
                    }
                }
                more
            }
            // LABEL and RSTRING: text kept in the cell itself.
            (0x0204 | 0x00d6, Some((row, column))) => {
                let text = u16_at(data, 6)
                    .and_then(|count| spelling.string(data, usize::from(count), 8))
                    .map(|(text, _)| text)
                    .unwrap_or_default();
                put(row, column, text)
            }
            // BOOLERR: TRUE, FALSE or an error.
            (0x0205, Some((row, column))) => match (data.get(6), data.get(7)) {
                (Some(&value), Some(0)) => put(
                    row,
                    column,
                    if value != 0 { "TRUE" } else { "FALSE" }.into(),
                ),
                (Some(&code), Some(_)) => put(row, column, error(code).into()),
                _ => true,
            },
            // FORMULA: its last result, a number unless its top two bytes are 0xffff.
            (0x0006, Some((row, column))) => match data.get(6..14) {
                Some(result) if result[6..8] == [0xff, 0xff] => match result[0] {
                    0 => {
                        waiting = Some((row, column));
                        true
                    }
                    1 => put(
                        row,
                        column,
                        if result[2] != 0 { "TRUE" } else { "FALSE" }.into(),
                    ),
                    2 => put(row, column, error(result[2]).into()),
                    _ => true,
                },
                Some(result) => put(
                    row,
                    column,
                    shown(
                        style,
                        f64::from_le_bytes(result.try_into().unwrap_or_default()),
                    ),
                ),
                None => true,
            },
            // STRING: the text a formula gave.
            (0x0207, _) => match waiting.take() {
                Some((row, column)) => {
                    let text = u16_at(data, 0)
                        .and_then(|count| spelling.string(data, usize::from(count), 2))
                        .map(|(text, _)| text)
                        .unwrap_or_default();
                    put(row, column, text)
                }
                None => true,
            },
            _ => true,
        };
        if !more {
            break;
        }
    }
    cells
        .into_iter()
        .map(|(row, cells)| {
            let width = cells
                .keys()
                .next_back()
                .map_or(0, |&last| usize::from(last) + 1);
            let mut values = vec![String::new(); width];
            for (column, value) in cells {
                values[usize::from(column)] = value;
            }
            ((u32::from(row) + 1).to_string(), values)
        })
        .collect()
}

/// The sheets of an Excel 2003 XML workbook, which Excel and many web sites save under
/// `.xls`: rows and cells, each perhaps placed by its `ss:Index`.
pub(super) fn xml_sheets(xml: &str, budget: usize) -> Vec<(String, super::Rows)> {
    use super::xml::{Token, local, tokens, unescape};
    fn named(attributes: &str, name: &str) -> Option<String> {
        super::xml::attribute(attributes, &format!("ss:{name}"))
            .or_else(|| super::xml::attribute(attributes, name))
            .map(std::borrow::Cow::into_owned)
    }
    let index = |attributes: &str| {
        named(attributes, "Index").and_then(|index| index.trim().parse::<usize>().ok())
    };
    let mut sheets = Vec::new();
    let mut sheet = (String::new(), super::Rows::new());
    let (mut row, mut column, mut merged) = (0usize, 0usize, 0usize);
    let mut cells: Vec<String> = Vec::new();
    // The type of the value being read and its text so far.
    let mut value: Option<(String, String)> = None;
    let mut comment = 0usize;
    let mut held = 0;
    for token in tokens(xml) {
        match token {
            Token::Open {
                name,
                attributes,
                empty,
            } => match local(name) {
                "Worksheet" => {
                    let name = named(attributes, "Name").unwrap_or_default();
                    sheet = (name, Vec::new());
                    row = 0;
                    if empty {
                        sheets.push(std::mem::take(&mut sheet));
                    }
                }
                "Row" => {
                    row = index(attributes).unwrap_or(row.saturating_add(1));
                    column = 0;
                    merged = 0;
                    cells.clear();
                }
                // A cell merged across the next few takes their columns too.
                "Cell" => {
                    column = index(attributes)
                        .unwrap_or(column.saturating_add(1).saturating_add(merged));
                    merged = named(attributes, "MergeAcross")
                        .and_then(|count| count.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                }
                "Comment" if !empty => comment += 1,
                "Data" if comment == 0 && !empty => {
                    let kind = named(attributes, "Type").unwrap_or_default();
                    value = Some((kind, String::new()));
                }
                _ => {}
            },
            Token::Close(name) => match local(name) {
                "Data" => {
                    let Some((kind, text)) = value.take() else {
                        continue;
                    };
                    let shown = match kind.as_str() {
                        "DateTime" => iso_date(&text),
                        "Boolean" => if text.trim() == "1" { "TRUE" } else { "FALSE" }.into(),
                        _ => text,
                    };
                    if (1..=super::MAX_COLUMNS).contains(&column) && !shown.is_empty() {
                        held += shown.len() + column.saturating_sub(cells.len());
                        if cells.len() < column {
                            cells.resize(column, String::new());
                        }
                        cells[column - 1] = shown;
                    }
                }
                "Comment" => comment = comment.saturating_sub(1),
                "Row" if !cells.is_empty() => {
                    sheet.1.push((row.to_string(), std::mem::take(&mut cells)));
                }
                "Worksheet" => sheets.push(std::mem::take(&mut sheet)),
                _ => {}
            },
            Token::Text(text) => {
                if let Some((_, value)) = &mut value {
                    value.push_str(&unescape(text));
                }
            }
        }
        if held > budget {
            if !cells.is_empty() {
                sheet.1.push((row.to_string(), std::mem::take(&mut cells)));
            }
            sheets.push(std::mem::take(&mut sheet));
            break;
        }
    }
    sheets
}

/// An XML workbook's date and time, `2024-03-15T13:30:00.000`, as `2024-03-15 13:30`;
/// a date alone at midnight, and a time alone on Excel's day 0.
fn iso_date(text: &str) -> String {
    let text = text.trim();
    let (date, time) = text.split_once('T').unwrap_or((text, ""));
    let mut time = time.split('.').next().unwrap_or_default();
    if time.matches(':').count() == 2 {
        time = time.strip_suffix(":00").unwrap_or(time);
    }
    match (date, time) {
        (date, "" | "00:00") => date.to_owned(),
        ("1899-12-31" | "1900-01-00", time) => time.to_owned(),
        (date, time) => format!("{date} {time}"),
    }
}
