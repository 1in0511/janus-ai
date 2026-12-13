//! Dates and times in a workbook. Excel keeps them as numbers, days since 1900 (or
//! 1904), and shows them as dates by the cell's number format; without it a model would
//! read 45366 for 15 March 2024.
use super::{
    Archive,
    xml::{Token, attribute, local, tokens},
};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Format {
    Date,
    /// A time of day, or with `elapsed` (`[h]:mm`) a length of time in hours.
    Time {
        elapsed: bool,
    },
    DateTime,
}

/// The number formats of a workbook's cell styles that show dates or times.
#[derive(Default)]
pub(super) struct Dates {
    /// By style index, the `s` of a cell.
    styles: Vec<Option<Format>>,
    from_1904: bool,
}

impl Dates {
    pub(super) fn load(archive: &Archive) -> Self {
        let mut custom = HashMap::new();
        let mut ids = Vec::new();
        if let Some(xml) = archive.text("xl/styles.xml") {
            let mut cell_styles = false;
            for token in tokens(&xml) {
                match token {
                    Token::Open {
                        name,
                        attributes,
                        empty,
                    } => match local(name) {
                        "numFmt" => {
                            if let (Some(id), Some(code)) = (
                                attribute(attributes, "numFmtId")
                                    .and_then(|id| id.trim().parse::<u32>().ok()),
                                attribute(attributes, "formatCode"),
                            ) {
                                custom.insert(id, code.into_owned());
                            }
                        }
                        "cellXfs" => cell_styles = !empty,
                        "xf" if cell_styles => ids.push(
                            attribute(attributes, "numFmtId")
                                .and_then(|id| id.trim().parse::<u32>().ok())
                                .unwrap_or(0),
                        ),
                        _ => {}
                    },
                    Token::Close(name) if local(name) == "cellXfs" => cell_styles = false,
                    _ => {}
                }
            }
        }
        let from_1904 = archive.text("xl/workbook.xml").is_some_and(|xml| {
            tokens(&xml).any(|token| {
                matches!(token, Token::Open { name, attributes, .. }
                    if local(name) == "workbookPr"
                        && attribute(attributes, "date1904")
                            .is_some_and(|value| matches!(value.trim(), "1" | "true")))
            })
        });
        Self::new(&custom, ids, from_1904)
    }

    /// The dates of a workbook whose cell styles have the number formats `ids`, by
    /// index, each a built-in one or one of `custom`.
    pub(super) fn new(custom: &HashMap<u32, String>, ids: Vec<u32>, from_1904: bool) -> Self {
        let styles = ids
            .into_iter()
            .map(|id| match custom.get(&id) {
                Some(code) => classify(code),
                None => built_in(id),
            })
            .collect();
        Self { styles, from_1904 }
    }

    /// A number in a cell of style `style`, as a date or time where its format shows
    /// one: `2024-03-15`, `13:30`, `2024-03-15 13:30` or, for a length of time, `36:00`.
    pub(super) fn show(&self, style: Option<usize>, value: &str) -> Option<String> {
        let format = (*self.styles.get(style?)?)?;
        let serial: f64 = value.trim().parse().ok()?;
        // Up to 31 December 9999, as far as Excel goes.
        if !(0.0..2_958_466.0).contains(&serial) {
            return None;
        }
        if let Format::Time { elapsed: true } = format {
            let seconds = (serial * 86_400.0).round() as i64;
            return Some(clock(seconds / 3600, seconds % 3600));
        }
        let mut days = serial.floor() as i64;
        let mut seconds = (serial.fract() * 86_400.0).round() as i64;
        if seconds == 86_400 {
            days += 1;
            seconds = 0;
        }
        // Day 1 is 1 January 1900 and Excel counts a 29 February 1900 that never was, so
        // days from 61 on are one more than the calendar's; 1904 workbooks count from 0.
        let since_1970 = if self.from_1904 {
            days - 24_107
        } else if days < 60 {
            days - 25_568
        } else {
            days - 25_569
        };
        let (year, month, day) = civil(since_1970);
        let date = format!("{year:04}-{month:02}-{day:02}");
        let time = clock(seconds / 3600, seconds % 3600);
        Some(match format {
            Format::Date => date,
            Format::Time { .. } => time,
            Format::DateTime => format!("{date} {time}"),
        })
    }
}

/// `hours:minutes`, with `:seconds` when there are any.
fn clock(hours: i64, rest: i64) -> String {
    let (minutes, seconds) = (rest / 60, rest % 60);
    if seconds == 0 {
        format!("{hours:02}:{minutes:02}")
    } else {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    }
}

/// The date `days` after 1 January 1970.
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let of_era = z.rem_euclid(146_097);
    let year_of_era = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * of_year + 2) / 153;
    let day = of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month as u32, day as u32)
}

/// Excel's own formats that show dates or times; 27 to 36 and 50 to 58 are those of
/// Chinese, Japanese and Korean versions.
fn built_in(id: u32) -> Option<Format> {
    match id {
        14..=17 | 27..=31 | 36 | 50..=54 | 57 | 58 => Some(Format::Date),
        18..=21 | 32..=35 | 45 | 47 | 55 | 56 => Some(Format::Time { elapsed: false }),
        46 => Some(Format::Time { elapsed: true }),
        22 => Some(Format::DateTime),
        _ => None,
    }
}

/// What a custom format code shows, read from its first section with quoted text,
/// escaped characters, padding and colours left out: `y` or `d` make a date, as does `m`
/// without `h` or `s`, where it is minutes; `h` or `s` make a time.
fn classify(code: &str) -> Option<Format> {
    let mut letters = String::new();
    let mut elapsed = false;
    let mut chars = code.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                for c in chars.by_ref() {
                    if c == '"' {
                        break;
                    }
                }
            }
            '\\' | '_' | '*' => {
                chars.next();
            }
            '[' => {
                let inner: String = chars.by_ref().take_while(|&c| c != ']').collect();
                let inner = inner.to_ascii_lowercase();
                if !inner.is_empty() && inner.chars().all(|c| matches!(c, 'h' | 'm' | 's')) {
                    elapsed = true;
                    letters.push_str(&inner);
                }
            }
            ';' => break,
            c => letters.push(c.to_ascii_lowercase()),
        }
    }
    let time = letters.contains(['h', 's']);
    let date = letters.contains(['y', 'd']) || letters.contains('m') && !time;
    match (date, time) {
        (true, true) => Some(Format::DateTime),
        (true, false) => Some(Format::Date),
        (false, true) => Some(Format::Time { elapsed }),
        (false, false) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_codes_are_told_apart() {
        for (code, format) in [
            ("yyyy/m/d", Some(Format::Date)),
            ("yyyy\"年\"m\"月\"d\"日\"", Some(Format::Date)),
            ("[$-F800]dddd, mmmm dd, yyyy", Some(Format::Date)),
            ("mmm-yy", Some(Format::Date)),
            ("h:mm AM/PM", Some(Format::Time { elapsed: false })),
            ("h\"时\"mm\"分\"", Some(Format::Time { elapsed: false })),
            ("[h]:mm:ss", Some(Format::Time { elapsed: true })),
            ("yyyy-mm-dd hh:mm", Some(Format::DateTime)),
            ("0.00", None),
            ("#,##0.00 [$€-1]", None),
            ("_(* #,##0_);_(* (#,##0);_(* \"-\"??_);_(@_)", None),
            ("\"$\"#,##0_);[Red](\"$\"#,##0)", None),
            ("General", None),
            ("0.00E+00", None),
        ] {
            assert_eq!(classify(code), format, "{code}");
        }
    }

    #[test]
    fn serial_numbers_become_dates_and_times() {
        let dates = Dates {
            styles: vec![
                None,
                Some(Format::Date),
                Some(Format::Time { elapsed: false }),
                Some(Format::DateTime),
                Some(Format::Time { elapsed: true }),
            ],
            from_1904: false,
        };
        let show = |style: usize, value: &str| dates.show(Some(style), value);
        assert_eq!(show(1, "45366"), Some("2024-03-15".into()));
        assert_eq!(show(1, "1"), Some("1900-01-01".into()));
        assert_eq!(show(1, "61"), Some("1900-03-01".into()));
        assert_eq!(show(1, "2958465"), Some("9999-12-31".into()));
        assert_eq!(show(2, "0.5416666666666666"), Some("13:00".into()));
        assert_eq!(show(2, "0.5000115740740741"), Some("12:00:01".into()));
        assert_eq!(show(3, "45366.75"), Some("2024-03-15 18:00".into()));
        assert_eq!(show(3, "45366.99999999"), Some("2024-03-16 00:00".into()));
        assert_eq!(show(4, "1.5"), Some("36:00".into()));
        // Plain numbers, text and styles past the list stay as they are.
        assert_eq!(show(0, "45366"), None);
        assert_eq!(show(1, "abc"), None);
        assert_eq!(show(1, "-1"), None);
        assert_eq!(dates.show(Some(9), "45366"), None);
        assert_eq!(dates.show(None, "45366"), None);
        let mac = Dates {
            from_1904: true,
            ..dates
        };
        assert_eq!(mac.show(Some(1), "0"), Some("1904-01-01".into()));
        assert_eq!(mac.show(Some(1), "43904"), Some("2024-03-15".into()));
    }
}
