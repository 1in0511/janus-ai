//! Text in the encodings Windows and older tools still write: UTF-16 with a byte-order
//! mark, and GB18030 (which covers GBK and GB2312), decoded with the system's own
//! converter.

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
    gb18030(bytes)
        .filter(|text| !text.chars().any(|c| c.is_control() && !c.is_whitespace()))
        .map(|text| (text, "GB18030"))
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
    let descriptor = unsafe { iconv_open(c"UTF-8".as_ptr(), c"GB18030".as_ptr()) };
    if descriptor as isize == -1 {
        return None;
    }
    // Each GB18030 byte becomes at most two UTF-8 bytes: two-byte characters become
    // three, and four-byte ones four.
    let mut out = vec![0u8; bytes.len() * 2 + 4];
    let mut input = bytes.as_ptr() as *mut c_char;
    let mut input_left = bytes.len();
    let mut output = out.as_mut_ptr() as *mut c_char;
    let mut output_left = out.len();
    // SAFETY: the pointers and counts describe `bytes` and `out`, which outlive the
    // call; iconv only reads the input.
    let result = unsafe {
        iconv(
            descriptor,
            &mut input,
            &mut input_left,
            &mut output,
            &mut output_left,
        )
    };
    // SAFETY: the descriptor came from iconv_open and is closed once.
    unsafe { iconv_close(descriptor) };
    if result == usize::MAX || input_left != 0 {
        return None;
    }
    out.truncate(out.len() - output_left);
    String::from_utf8(out).ok()
}

#[cfg(windows)]
fn gb18030(bytes: &[u8]) -> Option<String> {
    use windows_sys::Win32::Globalization::{MB_ERR_INVALID_CHARS, MultiByteToWideChar};
    const GB18030: u32 = 54936;
    let length = i32::try_from(bytes.len()).ok()?;
    // SAFETY: a null output buffer asks only for the length needed.
    let needed = unsafe {
        MultiByteToWideChar(
            GB18030,
            MB_ERR_INVALID_CHARS,
            bytes.as_ptr(),
            length,
            std::ptr::null_mut(),
            0,
        )
    };
    if needed <= 0 {
        return None;
    }
    let mut wide = vec![0u16; needed as usize];
    // SAFETY: `wide` holds the `needed` units the first call asked for.
    let written = unsafe {
        MultiByteToWideChar(
            GB18030,
            MB_ERR_INVALID_CHARS,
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
    String::from_utf16(&wide).ok()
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
        assert_eq!(decode(b"\xd6\xd0\x00"), None);
        assert_eq!(decode(b"\xff\xff\xff"), None);
    }
}
