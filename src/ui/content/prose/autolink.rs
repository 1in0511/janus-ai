use regex::Regex;
use std::{ops::Range, sync::OnceLock};

pub(super) fn ranges(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern = PATTERN.get_or_init(|| {
        Regex::new(r#"(?i)https?://[^\s<>"'`，。！？；：、（）【】《》「」『』“”‘’…]+"#).unwrap()
    });
    pattern.find_iter(text).filter_map(|found| {
        if text[..found.start()]
            .chars()
            .next_back()
            .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        {
            return None;
        }
        let url = trim_punctuation(found.as_str());
        let parsed = reqwest::Url::parse(url).ok()?;
        parsed.host_str()?;
        Some(found.start()..found.start() + url.len())
    })
}

fn trim_punctuation(mut url: &str) -> &str {
    const PAIRS: [(u8, u8); 3] = [(b'(', b')'), (b'[', b']'), (b'{', b'}')];
    let mut balance = [0isize; 3];
    for byte in url.bytes() {
        for (index, (open, close)) in PAIRS.iter().enumerate() {
            balance[index] += isize::from(byte == *open) - isize::from(byte == *close);
        }
    }
    while let Some(&last) = url.as_bytes().last() {
        if matches!(last, b'.' | b',' | b';' | b':' | b'!' | b'?') {
            url = &url[..url.len() - 1];
        } else if let Some(index) = PAIRS
            .iter()
            .enumerate()
            .position(|(index, (_, close))| last == *close && balance[index] < 0)
        {
            balance[index] += 1;
            url = &url[..url.len() - 1];
        } else {
            break;
        }
    }
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_addresses_keep_ports_paths_queries_and_balanced_brackets() {
        for (text, expected) in [
            (
                "地址：http://127.0.0.1:8000，打开。",
                vec!["http://127.0.0.1:8000"],
            ),
            (
                "(https://example.com/path_(one)).",
                vec!["https://example.com/path_(one)"],
            ),
            ("[http://[::1]:8000/docs].", vec!["http://[::1]:8000/docs"]),
            (
                "HTTP://localhost:5173/?a=1&b=2#preview",
                vec!["HTTP://localhost:5173/?a=1&b=2#preview"],
            ),
            (
                "http://localhost:3000; https://example.com",
                vec!["http://localhost:3000", "https://example.com"],
            ),
            (
                "https://example.com/中文路径。",
                vec!["https://example.com/中文路径"],
            ),
            (
                "http:// https://? javascript:alert(1) nothttps://example.com",
                vec![],
            ),
        ] {
            let found: Vec<_> = ranges(text).map(|range| &text[range]).collect();
            assert_eq!(found, expected, "{text}");
        }
    }
}
