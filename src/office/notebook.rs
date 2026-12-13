//! Jupyter notebooks as a model reads them: their JSON, line for line, with the base64
//! of pictures and other long outputs left out.

/// Shortest base64 string left out: a small icon is not worth a note.
const MIN_BASE64: usize = 512;
/// Longest other string kept whole, such as the script of an interactive chart.
const MAX_STRING: usize = 32 * 1024;
/// How much of such a string is kept.
const KEPT: usize = 1024;

/// Whether a file of that name is a notebook.
pub(crate) fn notebook(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".ipynb")
}

fn size_text(bytes: usize) -> String {
    if bytes < 1024 * 1024 {
        format!("{} KB", bytes.div_ceil(1024))
    } else {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    }
}

/// The notebook's text, with each long base64 string replaced by a note of its size and
/// other very long strings cut short, and how many strings were; lines stay where they
/// are, so line numbers and the other lines match the file.
pub(crate) fn compact(text: &str) -> (String, usize) {
    let mut out = String::with_capacity(text.len().min(1 << 20));
    let mut changed = 0;
    let bytes = text.as_bytes();
    let mut copied = 0;
    let mut at = 0;
    while let Some(offset) = bytes[at..].iter().position(|&byte| byte == b'"') {
        let start = at + offset + 1;
        // The string's end: the next quote that is not escaped. A line break ends a
        // string that is not closed, as in a damaged file.
        let mut end = start;
        while end < bytes.len() && !matches!(bytes[end], b'"' | b'\n') {
            end += if bytes[end] == b'\\' { 2 } else { 1 };
        }
        let end = end.min(bytes.len());
        let content = &text[start..end];
        let base64 = content.len() >= MIN_BASE64
            && content
                .replace("\\n", "")
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'='));
        if base64 {
            out.push_str(&text[copied..start]);
            out.push_str(&format!(
                "[{} of base64 left out]",
                size_text(content.len())
            ));
            copied = end;
            changed += 1;
        } else if content.len() > MAX_STRING {
            let mut cut = KEPT;
            while !content.is_char_boundary(cut) {
                cut -= 1;
            }
            // Not inside an escape.
            let backslashes = content[..cut]
                .bytes()
                .rev()
                .take_while(|&byte| byte == b'\\')
                .count();
            cut -= backslashes % 2;
            out.push_str(&text[copied..start + cut]);
            out.push_str(&format!(
                " …[{} more left out]",
                size_text(content.len() - cut)
            ));
            copied = end;
            changed += 1;
        }
        at = (end + 1).min(bytes.len());
        if at >= bytes.len() {
            break;
        }
    }
    out.push_str(&text[copied..]);
    (out, changed)
}
