//! Text in the encodings Windows and older tools still write: UTF-16 with a byte-order
//! mark; GB18030 (which covers GBK and GB2312), Big Five, Shift-JIS, EUC-KR and EUC-JP,
//! decoded with the system's own converter; and Windows-1252, which Western European
//! Windows uses.

/// Encodings to try for text with bytes above ASCII, by the label `charset` knows them
/// by and the name reported for them, in the order that wins a tie.
const LEGACY: [(&str, &str); 6] = [
    ("gb18030", "GB18030"),
    ("big5", "Big5"),
    ("shift_jis", "Shift-JIS"),
    ("euc-kr", "EUC-KR"),
    ("euc-jp", "EUC-JP"),
    ("windows-1252", "Windows-1252"),
];

/// How much of a file is enough to tell its encoding.
const SAMPLE: usize = 64 * 1024;

/// The text of `bytes` that are not UTF-8, and the encoding it was in; `None` when
/// they are not valid text in any of these either, or read like none of them.
pub(crate) fn decode(bytes: &[u8]) -> Option<(String, &'static str)> {
    if let Some(units) = bytes.strip_prefix(&[0xff, 0xfe]) {
        return utf16(units, u16::from_le_bytes).map(|text| (text, "UTF-16"));
    }
    if let Some(units) = bytes.strip_prefix(&[0xfe, 0xff]) {
        return utf16(units, u16::from_be_bytes).map(|text| (text, "UTF-16"));
    }
    if bytes.contains(&0) || bytes.is_ascii() {
        return None;
    }
    if let Some(text) = nearly_utf8(bytes) {
        return Some((text, "UTF-8"));
    }
    // Escape, bell and backspace are part of coloured terminal output, as in a saved log.
    let readable = |text: &String| {
        !text
            .chars()
            .any(|c| c.is_control() && !c.is_whitespace() && !matches!(c, '\x1b' | '\x07' | '\x08'))
    };
    // The encodings are told apart on the first lines; a line break is never part of
    // a character in any of them.
    let sample = match bytes
        .get(SAMPLE..)
        .and_then(|rest| rest.iter().position(|&b| b == b'\n'))
    {
        Some(end) => &bytes[..SAMPLE + end],
        None => bytes,
    };
    let mut scored: Vec<_> = LEGACY
        .iter()
        .filter_map(|&(label, name)| {
            let text = strict_cut(sample, label).filter(readable)?;
            let score = likeness(&text, label);
            // GBK is what most such files are in, and a list of rare characters in it
            // can read about as well in another encoding; that one has to read better.
            let preferred = if label == "gb18030" { 0.25 } else { 0.0 };
            (score > 0.0).then_some((score + preferred, label, name))
        })
        .collect();
    // Highest first; the sort is stable, so a tie keeps the order above.
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored.into_iter().find_map(|(_, label, name)| {
        let text = if sample.len() == bytes.len() {
            strict_cut(sample, label)
        } else {
            strict_cut(bytes, label).filter(readable)
        }?;
        Some((text, name))
    })
}

/// UTF-8 with a few bytes that are not, read with those bytes as U+FFFD: a character cut
/// off at the end, as a log still being written or a sample cut at a byte count leaves
/// it, or a stray byte from another encoding in text that is otherwise UTF-8. Text in the
/// other encodings holds few valid UTF-8 characters past ASCII among many that are not.
fn nearly_utf8(bytes: &[u8]) -> Option<String> {
    let (mut wide, mut bad) = (0usize, 0usize);
    let mut chunks = bytes.utf8_chunks().peekable();
    while let Some(chunk) = chunks.next() {
        wide += chunk.valid().chars().filter(|c| !c.is_ascii()).count();
        let invalid = chunk.invalid();
        let cut_off = chunks.peek().is_none()
            && std::str::from_utf8(invalid).is_err_and(|error| error.error_len().is_none());
        if !invalid.is_empty() && !cut_off {
            bad += 1;
        }
    }
    (wide > 0 && wide >= 8 * bad).then(|| String::from_utf8_lossy(bytes).into_owned())
}

/// `bytes` in the charset `label`, as [`strict`] reads them, but with a character cut
/// off at the end, as a log still being written leaves it, read as U+FFFD: one byte to
/// three of the four a GB18030 character takes, the first of them not ASCII. Windows-1252
/// has no characters of more than one byte to cut.
fn strict_cut(bytes: &[u8], label: &str) -> Option<String> {
    strict(bytes, label).or_else(|| {
        if label == "windows-1252" {
            return None;
        }
        (1..=3.min(bytes.len().saturating_sub(1))).find_map(|cut| {
            let (kept, tail) = bytes.split_at(bytes.len() - cut);
            if tail[0].is_ascii() {
                return None;
            }
            strict(kept, label).map(|text| text + "\u{fffd}")
        })
    })
}

/// `bytes` in the charset a document names, such as `cp936`, or `None` if any byte is
/// not valid there.
pub(crate) fn decode_strictly(bytes: &[u8], label: &str) -> Option<String> {
    strict(bytes, &label.trim().to_ascii_lowercase())
}

/// `bytes` in the charset `label`, failing at any byte that is not valid there.
fn strict(bytes: &[u8], label: &str) -> Option<String> {
    if label == "windows-1252" {
        return windows_1252(bytes);
    }
    let (name, page) = charset(label)?;
    let text = system(bytes, name, page, false);
    // Windows writes the euro sign in GBK as the single byte 0x80, which GB18030 leaves
    // out, and in Big5 as A3 E1, which not every iconv's Big5 has.
    let euro: &[u8] = match label {
        "gb18030" => b"\x80",
        "big5" => b"\xa3\xe1",
        _ => return text,
    };
    if text.is_none() && bytes.windows(euro.len()).any(|window| window == euro) {
        return with_euro(bytes, euro, name, page);
    }
    text
}

/// `bytes` through the system's converter: iconv by `name`, or Windows by code page.
fn system(bytes: &[u8], name: &'static std::ffi::CStr, page: u32, lossy: bool) -> Option<String> {
    #[cfg(unix)]
    {
        let _ = page;
        convert(bytes, name, lossy)
    }
    #[cfg(windows)]
    {
        let _ = name;
        convert(bytes, page, lossy)
    }
}

/// Text holding the euro sign as `euro` where a character starts, read in the charset
/// between them. Characters in GBK and Big5 take two bytes from a lead byte past 0x80,
/// and GB18030's four-byte ones have a digit second.
fn with_euro(
    bytes: &[u8],
    euro: &[u8],
    name: &'static std::ffi::CStr,
    page: u32,
) -> Option<String> {
    let mut text = String::new();
    let (mut start, mut at) = (0, 0);
    while at < bytes.len() {
        if bytes[at..].starts_with(euro) {
            text.push_str(&system(&bytes[start..at], name, page, false)?);
            text.push('€');
            at += euro.len();
            start = at;
            continue;
        }
        at += match bytes[at] {
            0x81..=0xfe if bytes.get(at + 1).is_some_and(u8::is_ascii_digit) => 4,
            0x81..=0xfe => 2,
            _ => 1,
        };
    }
    text.push_str(&system(
        &bytes[start.min(bytes.len())..],
        name,
        page,
        false,
    )?);
    Some(text)
}

/// How much `text`, read as `label`, looks like the language that encoding is for: the
/// average over its first characters past ASCII, from 3 for the most common ones down
/// to -1 for ones such text hardly has, such as private-use characters, kana in Chinese
/// or accented letters away from any other letter. Text read in the wrong encoding is
/// valid but mostly rare characters.
fn likeness(text: &str, label: &str) -> f64 {
    let chars: Vec<char> = text.chars().collect();
    let (mut total, mut count) = (0i64, 0i64);
    for (at, &c) in chars.iter().enumerate() {
        if c.is_ascii() {
            continue;
        }
        if count == 20_000 {
            break;
        }
        count += 1;
        total += if label == "windows-1252" {
            let before = at.checked_sub(1).map(|at| chars[at]);
            western(c, before, chars.get(at + 1).copied())
        } else {
            east_asian(c, label)
        };
    }
    if count == 0 {
        return 0.0;
    }
    total as f64 / count as f64
}

/// The most common Chinese characters, as written in mainland China and in Taiwan and
/// Hong Kong, which Japanese shares many of.
const COMMON_HAN: &str = "的一是不了在人有我他这个们中来上大为和国地到以说时要就出会可也你对生能而子\
    那得于着下自之年过发后作里用道行所然家种事成方多经么去法学如都同现当没动面起看定天分还进好小部其\
    些主样理心她本前开但因只从想实日军者意无力它与长把机十民第公此已工使情明性知全三又关点正业外将两\
    高间由问很最重并物手应战向头文体政美相见被利什二等产或新己制身果加西斯月话合回特代内信表化老给世\
    位次度门任常先海通教儿原东声提立及比员解水名真论处走义各入几口认条平系气题活更别打女变四神总何电\
    数安少报才结反受目太量再感建务做接必场件计管期市直资命山金指许统区保至形社便空决治展科司五基這們\
    來為國說時會對發後過裡麼經學現當沒動還進樣開從實與長機無關點業將兩間問應戰頭體見產話內給門東聲員\
    論處義幾認條係氣題變總電數報結務場計資許統區決稱價錢買賣據傳號請";

/// The most common Hangul syllables.
const COMMON_HANGUL: &str = "이다는의에고하가을를지로서한기사도리자아대수일그어시나정인으있것해적부상들게\
    주보장전과요라만구우제했던면성국내원회학세동관여야중연까말신무은니경위운실생공문화비소개계마저방할\
    및거습업미오각용년월등통결발점명후체물선단바함산행금영터와";

fn east_asian(c: char, label: &str) -> i64 {
    let japanese = matches!(label, "shift_jis" | "euc-jp");
    let korean = label == "euc-kr";
    match c {
        // Ideographic and full-width punctuation, letters and digits, dashes and quotes.
        '\u{3000}'..='\u{303f}' | '\u{ff01}'..='\u{ff5e}' | '\u{2010}'..='\u{2027}' => 1,
        '\u{2030}'..='\u{205e}' => 1,
        '\u{3040}'..='\u{30ff}' if japanese => 3,
        // Half-width katakana, which older Japanese data such as bank transfer files
        // is written in, but which Chinese text read as Shift-JIS is also full of.
        '\u{ff61}'..='\u{ff9f}' if japanese => 1,
        '\u{ac00}'..='\u{d7a3}' if korean => 1 + 2 * i64::from(COMMON_HANGUL.contains(c)),
        // Hanja and lone jamo are rare in Korean today.
        '\u{3130}'..='\u{318f}' | '\u{4e00}'..='\u{9fff}' if korean => 0,
        '\u{4e00}'..='\u{9fff}' => 1 + 2 * i64::from(COMMON_HAN.contains(c)),
        // Accented letters, circled numbers, Roman numerals, box drawing and shapes.
        '\u{a0}'..='\u{ff}' | '\u{2160}'..='\u{217f}' | '\u{2460}'..='\u{24ff}' => 0,
        '\u{2500}'..='\u{25ff}' => 0,
        _ => -1,
    }
}

/// Accented letters in Western text sit beside other letters; symbols stand alone.
fn western(c: char, before: Option<char>, after: Option<char>) -> i64 {
    let letter = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphabetic());
    let ascii = |c: Option<char>| c.is_none_or(|c| c.is_ascii());
    if c.is_alphabetic() && (letter(before) || letter(after)) {
        2
    } else if c.is_alphabetic() && ascii(before) && ascii(after)
        || "“”‘’–—…•€™°«»¿¡©®·§¶±×÷µ£¥¢½¼¾²³¹ºª\u{a0}".contains(c)
    {
        1
    } else {
        -1
    }
}

/// Windows-1252, as Western European versions of Windows write text; bytes it leaves
/// undefined are refused.
fn windows_1252(bytes: &[u8]) -> Option<String> {
    const HIGH: [char; 32] = [
        '€', '\0', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\0', 'Ž', '\0', '\0',
        '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\0', 'ž', 'Ÿ',
    ];
    bytes
        .iter()
        .map(|&byte| match byte {
            0x80..=0x9f => Some(HIGH[usize::from(byte - 0x80)]).filter(|c| *c != '\0'),
            _ => Some(char::from(byte)),
        })
        .collect()
}

/// `bytes` in the charset a web page or server names, such as `gbk`, `big5` or
/// `shift_jis`, read as browsers read them: bytes that are not valid there become U+FFFD.
/// `None` for UTF-8 and for charsets the system cannot convert.
pub(crate) fn decode_labeled(bytes: &[u8], label: &str) -> Option<String> {
    let label = label.trim().trim_matches(['"', '\'']).to_ascii_lowercase();
    let (name, page) = charset(&label)?;
    system(bytes, name, page, true)
}

/// The system's name for a charset and its Windows code page, by the labels pages use.
/// GBK and GB2312 are read as GB18030, Shift_JIS as Windows-31J and EUC-KR as code page
/// 949, the supersets that browsers use for them; Latin-1 and ASCII as Windows-1252.
fn charset(label: &str) -> Option<(&'static std::ffi::CStr, u32)> {
    Some(match label {
        "gbk" | "gb2312" | "gb_2312-80" | "x-gbk" | "gb18030" | "csgb2312" | "chinese"
        | "euc-cn" | "cp936" | "windows-936" => (c"GB18030", 54936),
        "big5" | "big5-hkscs" | "cn-big5" | "x-x-big5" | "csbig5" | "cp950" => (c"BIG5", 950),
        "shift_jis" | "shift-jis" | "sjis" | "x-sjis" | "ms_kanji" | "csshiftjis"
        | "windows-31j" | "cp932" => (c"CP932", 932),
        "euc-jp" | "x-euc-jp" | "cseucpkdfmtjapanese" => (c"EUC-JP", 20932),
        "euc-kr" | "ks_c_5601-1987" | "korean" | "windows-949" | "cp949" | "x-windows-949" => {
            (c"CP949", 949)
        }
        "iso-8859-1" | "latin1" | "l1" | "us-ascii" | "ascii" | "windows-1252" | "cp1252"
        | "iso8859-1" | "x-cp1252" => (c"CP1252", 1252),
        "windows-1250" | "cp1250" | "x-cp1250" => (c"CP1250", 1250),
        "windows-1251" | "cp1251" | "x-cp1251" => (c"CP1251", 1251),
        "windows-1253" | "cp1253" => (c"CP1253", 1253),
        "windows-1254" | "cp1254" | "iso-8859-9" | "latin5" => (c"CP1254", 1254),
        "windows-1255" | "cp1255" => (c"CP1255", 1255),
        "windows-1256" | "cp1256" => (c"CP1256", 1256),
        "windows-1257" | "cp1257" => (c"CP1257", 1257),
        "windows-1258" | "cp1258" => (c"CP1258", 1258),
        "iso-2022-jp" | "csiso2022jp" => (c"ISO-2022-JP", 50220),
        "iso-8859-2" | "latin2" => (c"ISO-8859-2", 28592),
        "iso-8859-5" => (c"ISO-8859-5", 28595),
        "iso-8859-7" => (c"ISO-8859-7", 28597),
        "iso-8859-15" | "latin-9" => (c"ISO-8859-15", 28605),
        "koi8-r" | "cskoi8r" => (c"KOI8-R", 20866),
        "koi8-u" => (c"KOI8-U", 21866),
        "tis-620" | "windows-874" | "iso-8859-11" => (c"CP874", 874),
        _ => return None,
    })
}

fn utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> Option<String> {
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    char::decode_utf16(bytes.as_chunks::<2>().0.iter().map(|pair| unit(*pair)))
        .collect::<Result<String, _>>()
        .ok()
}

/// `bytes` from the charset `from` through iconv; with `lossy`, a byte iconv cannot
/// convert becomes U+FFFD, and otherwise it fails the whole conversion.
#[cfg(unix)]
fn convert(bytes: &[u8], from: &std::ffi::CStr, lossy: bool) -> Option<String> {
    use std::ffi::{c_char, c_int, c_void};
    #[cfg_attr(target_os = "macos", link(name = "iconv"))]
    unsafe extern "C" {
        fn iconv_open(to: *const c_char, from: *const c_char) -> *mut c_void;
        fn iconv(
            descriptor: *mut c_void,
            input: *mut *mut c_char,
            input_left: *mut usize,
            output: *mut *mut c_char,
            output_left: *mut usize,
        ) -> usize;
        fn iconv_close(descriptor: *mut c_void) -> c_int;
    }
    // SAFETY: the names are NUL-terminated; a failed open returns -1, checked below.
    let descriptor = unsafe { iconv_open(c"UTF-8".as_ptr(), from.as_ptr()) };
    if descriptor as isize == -1 {
        return None;
    }
    // No byte becomes more than three UTF-8 bytes, U+FFFD included.
    let mut out = vec![0u8; bytes.len() * 3 + 4];
    let mut input = bytes.as_ptr() as *mut c_char;
    let mut input_left = bytes.len();
    let mut output = out.as_mut_ptr() as *mut c_char;
    let mut output_left = out.len();
    let mut failed = false;
    while input_left > 0 {
        // SAFETY: the pointers and counts describe what is left of `bytes` and `out`,
        // which outlive the call; iconv only reads the input.
        let result = unsafe {
            iconv(
                descriptor,
                &mut input,
                &mut input_left,
                &mut output,
                &mut output_left,
            )
        };
        if result != usize::MAX {
            break;
        }
        if !lossy || output_left < 3 {
            failed = true;
            break;
        }
        // SAFETY: one byte of input is left to skip, and three of output to fill.
        unsafe {
            input = input.add(1);
            std::ptr::copy_nonoverlapping("\u{fffd}".as_ptr(), output as *mut u8, 3);
            output = output.add(3);
        }
        input_left -= 1;
        output_left -= 3;
    }
    // SAFETY: the descriptor came from iconv_open and is closed once.
    unsafe { iconv_close(descriptor) };
    if failed {
        return None;
    }
    out.truncate(out.len() - output_left);
    String::from_utf8(out).ok()
}

/// `bytes` from the code page `page`; with `lossy`, bytes not valid there become U+FFFD,
/// and otherwise they fail the whole conversion.
#[cfg(windows)]
fn convert(bytes: &[u8], page: u32, lossy: bool) -> Option<String> {
    use windows_sys::Win32::Globalization::{MB_ERR_INVALID_CHARS, MultiByteToWideChar};
    if bytes.is_empty() {
        return Some(String::new());
    }
    let flags = if lossy { 0 } else { MB_ERR_INVALID_CHARS };
    let length = i32::try_from(bytes.len()).ok()?;
    // SAFETY: a null output buffer asks only for the length needed.
    let needed = unsafe {
        MultiByteToWideChar(page, flags, bytes.as_ptr(), length, std::ptr::null_mut(), 0)
    };
    if needed <= 0 {
        return None;
    }
    let mut wide = vec![0u16; needed as usize];
    // SAFETY: `wide` holds the `needed` units the first call asked for.
    let written = unsafe {
        MultiByteToWideChar(
            page,
            flags,
            bytes.as_ptr(),
            length,
            wide.as_mut_ptr(),
            needed,
        )
    };
    if written <= 0 {
        return None;
    }
    wide.truncate(written as usize);
    Some(String::from_utf16_lossy(&wide))
}

#[cfg(test)]
mod tests {
    use super::decode;

    #[test]
    fn utf16_and_gb18030_text_is_decoded() {
        let mut utf16 = vec![0xff, 0xfe];
        utf16.extend(
            "名称,数量\r\n苹果,3"
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        );
        assert_eq!(
            decode(&utf16),
            Some(("名称,数量\r\n苹果,3".into(), "UTF-16"))
        );
        let mut big = vec![0xfe, 0xff];
        big.extend("é".encode_utf16().flat_map(u16::to_be_bytes));
        assert_eq!(decode(&big), Some(("é".into(), "UTF-16")));
        // "中文,123" and "é" in GBK.
        let gbk = b"\xd6\xd0\xce\xc4,123\r\n\xa8\xa6";
        assert_eq!(decode(gbk), Some(("中文,123\r\né".into(), "GB18030")));
        assert_eq!(decode(b"plain ascii"), None);
        // Accented letters in Windows-1252 also pair up as GBK characters; they are
        // read as what they are.
        assert_eq!(
            decode(b"M\xfcller, R\xe9sum\xe9s \x93quoted\x94"),
            Some(("Müller, Résumés “quoted”".into(), "Windows-1252"))
        );
        assert_eq!(decode(b"\xd6\xd0\x00"), None);
        // A character cut off at the end, as in a log still being written, does not
        // make the rest unreadable.
        assert_eq!(
            decode(b"\xd6\xd0\xce\xc4,123\r\n\xd6\xd0\xce\xc4\xd6"),
            Some(("中文,123\r\n中文\u{fffd}".into(), "GB18030"))
        );
        // Control characters and bytes Windows-1252 leaves out are no text.
        assert_eq!(decode(b"\xe9\x01\x02"), None);
        assert_eq!(decode(b"caf\xe9 \x81"), None);
    }

    #[test]
    fn big5_shift_jis_and_korean_text_is_told_from_gbk() {
        let cases: [(&[u8], &str, &str); 9] = [
            (
                b"\xa6W\xba\xd9,\xbc\xc6\xb6q\r\n\xc4\xab\xaaG,3",
                "名稱,數量\r\n蘋果,3",
                "Big5",
            ),
            (
                b"\xc1c\xc5\xe9\xa4\xa4\xa4\xe5\xaa\xba\xa4\xba\xaee",
                "繁體中文的內容",
                "Big5",
            ),
            (
                b"\x96\xbc\x91O,\x90\x94\x97\xca\r\n\x82\xe8\x82\xf1\x82\xb2,3",
                "名前,数量\r\nりんご,3",
                "Shift-JIS",
            ),
            (
                b"\x93\xfa\x96{\x8c\xea\x82\xcc\x83e\x83L\x83X\x83g",
                "日本語のテキスト",
                "Shift-JIS",
            ),
            (
                b"\xcc\xbe\xc1\xb0,\xbf\xf4\xce\xcc\r\n\xa4\xea\xa4\xf3\xa4\xb4,3",
                "名前,数量\r\nりんご,3",
                "EUC-JP",
            ),
            (
                b"\xc0\xcc\xb8\xa7,\xbc\xf6\xb7\xae\r\n\xbb\xe7\xb0\xfa,3",
                "이름,수량\r\n사과,3",
                "EUC-KR",
            ),
            (
                b"\xc7\xd1\xb1\xb9\xbe\xee \xc5\xd8\xbd\xba\xc6\xae\xc0\xd4\xb4\xcf\xb4\xd9",
                "한국어 텍스트입니다",
                "EUC-KR",
            ),
            (
                b"\xbf\xcd\xbb\xa7\xc3\xfb\xb5\xa5\xa3\xba\xd5\xc5\xc8\xfd\xa1\xa2\xc0\xee\xcb\xc4",
                "客户名单：张三、李四",
                "GB18030",
            ),
            (
                b"na\xefve caf\xe9 \xe0 la carte",
                "naïve café à la carte",
                "Windows-1252",
            ),
        ];
        for (bytes, text, name) in cases {
            assert_eq!(decode(bytes), Some((text.into(), name)), "{text}");
        }
        // Past the first lines, the whole file is still read in the encoding they show.
        let mut long = b"\xd6\xd0\xce\xc4\n".repeat(20_000);
        long.extend(b"\xa8\xa6");
        let (text, name) = decode(&long).unwrap();
        assert_eq!((text.chars().count(), name), (60_001, "GB18030"));
        // Bytes that are valid in some encoding but read like none of them are refused.
        assert_eq!(decode(b"\x82 \x89 \x82"), None);
    }

    #[test]
    fn nearly_utf8_text_euro_signs_and_coloured_logs_are_read() {
        // A log cut off inside its last character is still UTF-8.
        let mut cut = "中文日志\n第二行".as_bytes().to_vec();
        cut.pop();
        assert_eq!(
            decode(&cut),
            Some(("中文日志\n第二\u{fffd}".into(), "UTF-8"))
        );
        // So is UTF-8 text with one stray Latin-1 byte in it.
        let mut stray = "Résumé: café crème, brûlée à la française, élève"
            .as_bytes()
            .to_vec();
        stray.extend(b" \xe9t\xe9");
        let (text, name) = decode(&stray).unwrap();
        assert_eq!(name, "UTF-8");
        assert!(text.starts_with("Résumé: café crème"), "{text}");
        // A Latin-1 file with no UTF-8 in it is still read as Windows-1252.
        assert_eq!(decode(b"caf\xe9"), Some(("café".into(), "Windows-1252")));
        // Coloured output saved in GBK.
        assert_eq!(
            decode(b"\x1b[31m\xd6\xd0\xce\xc4\x1b[0m"),
            Some(("\x1b[31m中文\x1b[0m".into(), "GB18030"))
        );
        // The euro sign as Windows writes it in GBK, beside a character whose second
        // byte is also 0x80, and in Big5.
        assert_eq!(
            decode(b"\xbc\xdb\xb8\xf1\xb1\xed\x80100 \x81\x80"),
            Some(("价格表€100 亐".into(), "GB18030"))
        );
        assert_eq!(
            decode(b"\xbb\xf9\xae\xe6\xaa\xed\xa3\xe1100"),
            Some(("價格表€100".into(), "Big5"))
        );
    }

    #[test]
    fn pages_in_the_charsets_they_name_are_read_and_bad_bytes_kept_as_replacements() {
        use super::decode_labeled;
        // "中文网页" in GBK, labeled as GB2312 the way older Chinese sites do.
        assert_eq!(
            decode_labeled(b"<p>\xd6\xd0\xce\xc4\xcd\xf8\xd2\xb3</p>", "GB2312").as_deref(),
            Some("<p>中文网页</p>")
        );
        // "日本語" in Shift_JIS, "繁體" in Big5 and "한국어" in EUC-KR.
        assert_eq!(
            decode_labeled(b"\x93\xfa\x96\x7b\x8c\xea", "Shift_JIS").as_deref(),
            Some("日本語")
        );
        assert_eq!(
            decode_labeled(b"\xc1\x63\xc5\xe9", "big5").as_deref(),
            Some("繁體")
        );
        assert_eq!(
            decode_labeled(b"\xc7\xd1\xb1\xb9\xbe\xee", "\"euc-kr\"").as_deref(),
            Some("한국어")
        );
        assert_eq!(
            decode_labeled(b"\xcf\xf0\xe8\xe2\xe5\xf2", "windows-1251").as_deref(),
            Some("Привет")
        );
        assert_eq!(
            decode_labeled(b"caf\xe9 \x93ok\x94", "ISO-8859-1").as_deref(),
            Some("café “ok”")
        );
        // A byte the charset has no character for is replaced, and the rest is still read.
        let broken = decode_labeled(b"\xd6\xd0\xff\xce\xc4", "gbk").unwrap();
        assert!(
            broken.starts_with('中') && broken.ends_with('文'),
            "{broken}"
        );
        // Windows maps some such bytes to a private-use character of its own instead.
        assert!(cfg!(windows) || broken.contains('\u{fffd}'), "{broken}");
        assert_eq!(decode_labeled(b"abc", "utf-8"), None);
        assert_eq!(decode_labeled(b"abc", "x-unknown"), None);
    }
}
