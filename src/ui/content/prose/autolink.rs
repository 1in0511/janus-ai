use regex::Regex;
use std::{ops::Range, sync::OnceLock};

pub(super) fn ranges(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern = PATTERN.get_or_init(|| {
        // An apostrophe stays, as in `/wiki/Conway's_Game_of_Life`; one that ends the
        // address, as a closing quote, is trimmed with the other punctuation.
        Regex::new(r#"(?i)https?://[^\s<>"`，。！？；：、（）【】《》「」『』“”‘’…]+"#).unwrap()
    });
    pattern.find_iter(text).filter_map(|found| {
        if text[..found.start()]
            .chars()
            .next_back()
            .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        {
            return None;
        }
        let url = trim_punctuation(before_chinese(found.as_str()));
        let parsed = reqwest::Url::parse(url).ok()?;
        parsed.host_str()?;
        Some(found.start()..found.start() + url.len())
    })
}

/// `url` up to Chinese, Japanese or Korean written straight after a letter or digit, as in
/// `访问https://example.com了解更多`, where the sentence goes on without a space. After a
/// `/`, `=` or other separator such text is a path or a query, as in `/wiki/中国`.
fn before_chinese(url: &str) -> &str {
    let mut previous = ' ';
    for (at, ch) in url.char_indices() {
        let cjk = matches!(ch as u32,
            0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x3FFFF);
        if cjk && previous.is_ascii_alphanumeric() {
            return &url[..at];
        }
        previous = ch;
    }
    url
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
        if matches!(last, b'.' | b',' | b';' | b':' | b'!' | b'?' | b'\'') {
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
                "访问https://example.com了解更多，或见https://github.com/a/b查看。",
                vec!["https://example.com", "https://github.com/a/b"],
            ),
            (
                "https://zh.wikipedia.org/wiki/中国 https://a.example/s?q=中文 https://例子.测试/页",
                vec![
                    "https://zh.wikipedia.org/wiki/中国",
                    "https://a.example/s?q=中文",
                    "https://例子.测试/页",
                ],
            ),
            (
                "https://de.wikipedia.org/wiki/Straße",
                vec!["https://de.wikipedia.org/wiki/Straße"],
            ),
            (
                "See https://en.wikipedia.org/wiki/Conway's_Game_of_Life or 'https://example.com'.",
                vec![
                    "https://en.wikipedia.org/wiki/Conway's_Game_of_Life",
                    "https://example.com",
                ],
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
