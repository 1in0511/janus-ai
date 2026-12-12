//! Text in the encodings Windows and older tools still write: UTF-16 with a byte-order
//! mark, GB18030 (which covers GBK and GB2312), decoded with the system's own
//! converter, and Windows-1252, which Western European Windows uses.

/// The text of `bytes` that are not UTF-8, and the encoding it was in; `None` when
/// they are not valid text in any of these either.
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
    let readable = |text: &String| !text.chars().any(|c| c.is_control() && !c.is_whitespace());
    if chinese(bytes)
        && let Some(text) = gb18030(bytes).filter(readable)
    {
        return Some((text, "GB18030"));
    }
    windows_1252(bytes)
        .filter(readable)
        .map(|text| (text, "Windows-1252"))
}

/// Whether two-byte characters look like Chinese in GBK rather than accented letters
/// in a Western encoding, which GBK would also take: Chinese characters and
/// punctuation have both bytes high, while "é" followed by a letter pairs a high byte
/// with a low one.
fn chinese(bytes: &[u8]) -> bool {
    let (mut pairs, mut mixed) = (0usize, 0usize);
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] < 0x80 {
            at += 1;
            continue;
        }
        match bytes.get(at + 1) {
            // A four-byte GB18030 sequence: high, digit, high, digit.
            Some(0x30..=0x39) => at += 4,
            Some(&trail) => {
                pairs += 1;
                mixed += usize::from(trail < 0x80);
                at += 2;
            }
            None => return false,
        }
    }
    mixed * 5 <= pairs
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
    #[cfg(unix)]
    {
        let _ = page;
        convert(bytes, name, true)
    }
    #[cfg(windows)]
    {
        let _ = name;
        convert(bytes, page, true)
    }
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
    if bytes.len() % 2 != 0 {
        return None;
    }
    char::decode_utf16(bytes.chunks_exact(2).map(|pair| unit([pair[0], pair[1]])))
        .collect::<Result<String, _>>()
        .ok()
}

#[cfg(unix)]
fn gb18030(bytes: &[u8]) -> Option<String> {
    convert(bytes, c"GB18030", false)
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

#[cfg(windows)]
fn gb18030(bytes: &[u8]) -> Option<String> {
    convert(bytes, 54936, false)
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
        // Control characters and bytes Windows-1252 leaves out are no text.
        assert_eq!(decode(b"\xe9\x01\x02"), None);
        assert_eq!(decode(b"caf\xe9 \x81"), None);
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
