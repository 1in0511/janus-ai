use super::{MAX_FILE_BYTES, MAX_OUTPUT_BYTES, flag, string};
use crate::{
    domain::changes::FileChange,
    workspace::{
        Workspace,
        paths::{denied, is_entry_link, writable},
    },
};
use cap_std::fs::{Dir, OpenOptions};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

/// Says in a tool's result where the copies of what undo cannot put back are kept, and
/// how many of those files were not copied.
pub(super) fn kept_note(output: &mut Value, keeper: &super::kept::Keeper) {
    if let Some(place) = keeper.place() {
        output["kept_copies"] = json!(keeper.kept);
        output["kept_in"] = json!(place.to_string_lossy());
        output["kept_days"] = json!(super::kept::KEPT_FOR.as_secs() / 86_400);
    }
    if keeper.missed > 0 {
        output["not_kept"] = json!(keeper.missed);
    }
}

/// A regular UTF-8 text file in the workspace, at most 1 MiB.
pub(super) fn read_text(dir: &Dir, path: &Path) -> Result<String, String> {
    text(read_small(dir, path)?)
}

/// A text file in the workspace, at most 50 MiB, in UTF-8 or another encoding read_file
/// reads, such as GBK.
pub(super) fn read_long_text(dir: &Dir, path: &Path) -> Result<String, String> {
    decoded(read_long(dir, path)?)
}

/// How much of a file tells whether it is binary data.
const HEAD_BYTES: u64 = 8 * 1024;

/// Whether the start of a file is binary data: a NUL byte, where it is not UTF-16 text.
fn binary(head: &[u8]) -> bool {
    head.contains(&0) && !head.starts_with(&[0xFF, 0xFE]) && !head.starts_with(&[0xFE, 0xFF])
}

/// Whether a file starts as binary data, so a long one need not be read to be passed
/// over.
pub(super) fn starts_binary(dir: &Dir, path: &Path) -> bool {
    let mut head = Vec::new();
    crate::workspace::open_to_read(dir, path)
        .and_then(|file| file.take(HEAD_BYTES).read_to_end(&mut head))
        .is_ok_and(|_| binary(&head))
}

/// A text file in the workspace, at most 50 MiB; one that starts as binary data is
/// refused without being read whole.
fn read_long(dir: &Dir, path: &Path) -> Result<Vec<u8>, String> {
    let mut file = crate::workspace::open_to_read(dir, path)
        .map_err(|error| denied(&error, t!("无法打开文件", "Cannot open the file")))?;
    let too_long = || {
        t!(
            "文件超过 50 MiB，请使用命令工具处理",
            "The file exceeds 50 MiB; use the command tool"
        )
        .to_owned()
    };
    if file
        .metadata()
        .is_ok_and(|metadata| metadata.len() > MAX_DOCUMENT_BYTES)
    {
        return Err(too_long());
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(HEAD_BYTES)
        .read_to_end(&mut bytes)
        .map_err(|_| t!("无法读取文件", "Cannot read the file"))?;
    if binary(&bytes) {
        return Err(t!("文件包含二进制数据", "The file contains binary data").into());
    }
    file.take(MAX_DOCUMENT_BYTES + 1 - bytes.len() as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| t!("无法读取文件", "Cannot read the file"))?;
    if bytes.len() as u64 > MAX_DOCUMENT_BYTES {
        return Err(too_long());
    }
    Ok(bytes)
}

fn decoded(bytes: Vec<u8>) -> Result<String, String> {
    match std::str::from_utf8(&bytes) {
        Ok(_) => text(bytes),
        Err(_) => match crate::platform::encoding::decode(&bytes) {
            Some((text, _)) => Ok(text),
            None => text(bytes),
        },
    }
}

/// A regular file in the workspace, at most 1 MiB.
fn read_small(dir: &Dir, path: &Path) -> Result<Vec<u8>, String> {
    let file = crate::workspace::open_to_read(dir, path)
        .map_err(|error| denied(&error, t!("无法打开文件", "Cannot open the file")))?;
    if !file
        .metadata()
        .map_err(|_| t!("无法读取文件信息", "Cannot read the file information"))?
        .is_file()
    {
        return Err(t!(
            "只能读取普通文本文件",
            "Only regular text files can be read"
        )
        .into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| t!("无法读取文件", "Cannot read the file"))?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(t!(
            "文件超过 1 MiB，请使用命令工具处理",
            "The file exceeds 1 MiB; use the command tool"
        )
        .into());
    }
    Ok(bytes)
}

fn text(bytes: Vec<u8>) -> Result<String, String> {
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return Err(t!(
            "文件是 UTF-16 编码，可用 run_command 读取，或把它转换为 UTF-8",
            "The file is UTF-16 encoded; read it with run_command, or convert it to UTF-8"
        )
        .into());
    }
    if bytes.contains(&0) {
        return Err(t!("文件包含二进制数据", "The file contains binary data").into());
    }
    String::from_utf8(bytes).map_err(|_| {
        t!("文件不是 UTF-8 文本（可能是 GBK 等其他编码），可用 run_command 读取，或把它转换为 UTF-8", "The file is not UTF-8 text (it may use another encoding such as GBK); read it with run_command, or convert it to UTF-8")
            .into()
    })
}

/// Largest PDF, Office or text file `read_file` takes, and most text it keeps from a
/// document.
pub(super) const MAX_DOCUMENT_BYTES: u64 = 50 * 1024 * 1024;
const MAX_DOCUMENT_TEXT: usize = 8 * 1024 * 1024;

/// A PDF or Office file in the workspace, to be read as its text.
fn read_document(dir: &Dir, path: &Path) -> Result<Vec<u8>, String> {
    let file = crate::workspace::open_to_read(dir, path)
        .map_err(|error| denied(&error, t!("无法打开文件", "Cannot open the file")))?;
    let mut bytes = Vec::new();
    file.take(MAX_DOCUMENT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| t!("无法读取文件", "Cannot read the file"))?;
    if bytes.len() as u64 > MAX_DOCUMENT_BYTES {
        return Err(t!(
            "文件超过 50 MiB，请使用命令工具处理",
            "The file exceeds 50 MiB; use the command tool"
        )
        .into());
    }
    Ok(bytes)
}

/// The text of a PDF or Office file, kept for the few files read last: a long one is
/// read in parts, each a call of its own.
fn document_text(
    dir: &Dir,
    full: &Path,
    path: &Path,
    office: Option<crate::office::Kind>,
) -> Result<std::sync::Arc<str>, String> {
    type Key = (std::path::PathBuf, u64, Option<cap_std::time::SystemTime>);
    static READ: std::sync::Mutex<Vec<(Key, std::sync::Arc<str>)>> =
        std::sync::Mutex::new(Vec::new());
    let key = dir
        .metadata(path)
        .ok()
        .map(|metadata| (full.to_path_buf(), metadata.len(), metadata.modified().ok()));
    if let Some(key) = &key
        && let Ok(mut read) = READ.lock()
        && let Some(at) = read.iter().position(|(entry, _)| entry == key)
    {
        let entry = read.remove(at);
        let text = entry.1.clone();
        read.push(entry);
        return Ok(text);
    }
    let bytes = read_document(dir, path)?;
    let text: std::sync::Arc<str> = match office {
        Some(kind) => crate::office::text(kind, &bytes, MAX_DOCUMENT_TEXT)?,
        None => pdf_text(&bytes)?,
    }
    .into();
    if let Some(key) = key
        && let Ok(mut read) = READ.lock()
    {
        if read.len() >= 4 {
            drop(read.remove(0));
        }
        read.push((key, text.clone()));
    }
    Ok(text)
}

/// The text of a PDF, pages marked `[Page n]`.
fn pdf_text(bytes: &[u8]) -> Result<String, String> {
    crate::pdf::text(bytes, MAX_DOCUMENT_TEXT).map_err(|problem| {
        match problem {
            crate::pdf::Problem::NotPdf => t!("文件不是有效的 PDF", "The file is not a valid PDF"),
            crate::pdf::Problem::Encrypted => t!(
                "PDF 需要密码才能打开（或用了 Janus 不支持的保护方式），无法取出文字",
                "The PDF needs a password to open (or is protected in a way Janus does not support); its text cannot be taken out"
            ),
            crate::pdf::Problem::NoText => t!(
                "PDF 没有文字层（可能是扫描件）；能看图片时可以用 view_image 查看页面截图",
                "The PDF has no text layer (it may be a scan); with a model that takes images, view a picture of a page with view_image"
            ),
            crate::pdf::Problem::Unmapped => t!(
                "PDF 里的文字用的字体没有说明每个字是什么，无法取出；能看图片时可以用 view_image 查看页面截图",
                "The PDF draws its text with fonts that do not say which characters they are, so it cannot be taken out; with a model that takes images, view a picture of a page with view_image"
            ),
        }
        .into()
    })
}

/// A name for a temporary file next to `path`.
pub(super) fn staging(path: &Path) -> Result<std::path::PathBuf, String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let parent = path
        .parent()
        .ok_or(t!("无效的文件路径", "Invalid file path"))?;
    Ok(parent.join(format!(
        ".janus-write-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )))
}

/// Write `content` to a new temporary file next to `path`, keeping `path`'s permissions
/// if it exists. The caller moves it into place.
pub(super) fn stage(dir: &Dir, path: &Path, content: &str) -> Result<std::path::PathBuf, String> {
    if content.len() > MAX_FILE_BYTES {
        return Err(t!(
            "单次写入不能超过 1 MiB",
            "A single write cannot exceed 1 MiB"
        )
        .into());
    }
    let temporary = staging(path)?;
    let mut file = dir
        .open_with(&temporary, OpenOptions::new().write(true).create_new(true))
        .map_err(|error| {
            denied(
                &error,
                t!("无法创建临时文件", "Cannot create a temporary file"),
            )
        })?;
    let result = (|| {
        if let Ok(metadata) = dir.metadata(path) {
            file.set_permissions(metadata.permissions())
                .map_err(|_| t!("无法保留文件权限", "Cannot preserve the file permissions"))?;
        }
        file.write_all(content.as_bytes())
            .map_err(|_| t!("无法写入文件", "Cannot write the file"))?;
        Ok(())
    })();
    drop(file);
    match result {
        Ok(()) => Ok(temporary),
        Err(error) => {
            let _ = dir.remove_file(&temporary);
            Err(error)
        }
    }
}

/// Replace `path` with `content` atomically.
pub(super) fn replace(dir: &Dir, path: &Path, content: &str) -> Result<(), String> {
    let temporary = stage(dir, path, content)?;
    dir.rename(&temporary, dir, path).map_err(|error| {
        let _ = dir.remove_file(&temporary);
        denied(&error, t!("无法替换文件", "Cannot replace the file"))
    })
}

/// Mostly CRLF line endings, as files edited on Windows often have. `read_file` shows
/// lines without their `\r`, so text the model writes back for such a file uses `\n`.
fn uses_crlf(text: &str) -> bool {
    let crlf = text.matches("\r\n").count();
    crlf > 0 && crlf * 2 >= text.matches('\n').count()
}

/// `text` with each `\n` not already after a `\r` turned into `\r\n`.
fn to_crlf(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + text.len() / 32);
    let mut previous = '\0';
    for c in text.chars() {
        if c == '\n' && previous != '\r' {
            out.push('\r');
        }
        out.push(c);
        previous = c;
    }
    out
}

/// Mostly CRLF line endings in raw bytes, in UTF-8, legacy encodings or UTF-16.
fn crlf_bytes(bytes: &[u8]) -> bool {
    let count = |pattern: &[u8]| {
        bytes
            .windows(pattern.len())
            .filter(|w| *w == pattern)
            .count()
    };
    let crlf = count(b"\r\n") + count(b"\r\0\n\0") + count(b"\0\r\0\n");
    crlf > 0 && crlf * 2 >= count(b"\n")
}

/// The first 64 KiB of a file, empty if it cannot be read.
fn read_head(dir: &Dir, path: &Path) -> Vec<u8> {
    let mut head = Vec::new();
    if let Ok(file) = crate::workspace::open_to_read(dir, path) {
        let _ = file.take(64 * 1024).read_to_end(&mut head);
    }
    head
}

/// What kind of document `path` is, by its name, if one whose text read_file shows
/// but which is not itself text; in English with its article, as "an Excel workbook".
fn document(path: &Path) -> Option<&'static str> {
    let name = path.to_string_lossy();
    let pdf = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"));
    match crate::office::kind(&name) {
        _ if pdf => Some(t!("PDF 文件", "a PDF file")),
        Some(crate::office::Kind::Word | crate::office::Kind::Doc) => {
            Some(t!("Word 文档", "a Word document"))
        }
        Some(crate::office::Kind::Excel | crate::office::Kind::Xls) => {
            Some(t!("Excel 工作簿", "an Excel workbook"))
        }
        Some(crate::office::Kind::PowerPoint | crate::office::Kind::Ppt) => {
            Some(t!("PowerPoint 演示文稿", "a PowerPoint presentation"))
        }
        Some(crate::office::Kind::OpenText) => {
            Some(t!("OpenDocument 文本", "an OpenDocument text"))
        }
        Some(crate::office::Kind::OpenSheet) => {
            Some(t!("OpenDocument 电子表格", "an OpenDocument spreadsheet"))
        }
        Some(crate::office::Kind::OpenSlides) => {
            Some(t!("OpenDocument 演示文稿", "an OpenDocument presentation"))
        }
        Some(crate::office::Kind::Epub) => Some(t!("EPUB 电子书", "an EPUB book")),
        Some(crate::office::Kind::Rtf) => Some(t!("RTF 文档", "an RTF document")),
        Some(crate::office::Kind::Email) => Some(t!("电子邮件", "an email message")),
        Some(crate::office::Kind::Outlook) => Some(t!("Outlook 邮件", "an Outlook message")),
        Some(crate::office::Kind::Zip) => Some(t!("ZIP 压缩包", "a ZIP archive")),
        Some(crate::office::Kind::Tar) => Some(t!("tar 归档", "a tar archive")),
        Some(crate::office::Kind::Gzip) => Some(t!("gzip 压缩文件", "a gzip file")),
        None => None,
    }
}

pub(super) fn edited(before: &str, args: &Value) -> Result<String, String> {
    edited_by(before, args, true)
}

/// `edited`; with `by_number` false, `read_file` line numbers in `old_text` do not pick
/// the place, as in a batch where earlier edits to the file have moved its lines since
/// they were read.
pub(super) fn edited_by(before: &str, args: &Value, by_number: bool) -> Result<String, String> {
    let old = string(args, "old_text")?;
    let new = string(args, "new_text")?;
    if old.is_empty() {
        return Err(t!(
            "old_text 不能为空；创建或完全替换文件请用 write_file",
            "old_text cannot be empty; use write_file to create or fully replace a file"
        )
        .into());
    }
    let after = edit_text(
        before,
        old,
        new,
        flag(args, "replace_all"),
        by_number,
        flag(args, super::WHOLE_LINES),
    )?;
    if after.len() > MAX_FILE_BYTES {
        return Err(too_large_after());
    }
    Ok(after)
}

fn too_large_after() -> String {
    t!("修改后的文件超过 1 MiB", "The modified file exceeds 1 MiB").into()
}

/// `text` edited by `edit` without its byte order mark, which read_file does not show,
/// and with the mark kept.
pub(super) fn with_mark(
    text: &str,
    edit: impl FnOnce(&str) -> Result<String, String>,
) -> Result<String, String> {
    match text.strip_prefix('\u{feff}') {
        Some(body) => Ok(format!("\u{feff}{}", edit(body)?)),
        None => edit(text),
    }
}

/// `before` with `old` replaced by `new`: as written; else in the file's CRLF line
/// endings, which `read_file` does not show; else whole lines with the spaces at their
/// ends left out; else, when `old` was copied with `read_file`'s line numbers, the lines
/// those numbers name. With `whole`, as for a patch's hunks, the text is whole lines
/// and matches only where a line starts, its indent aside.
fn edit_text(
    before: &str,
    old: &str,
    new: &str,
    all: bool,
    by_number: bool,
    whole: bool,
) -> Result<String, String> {
    // In a CRLF file the CRLF spelling goes first: old text that begins or ends with a
    // line break matches the `\n` of a `\r\n` as written, and would leave its `\r`.
    let tries = if uses_crlf(before) {
        [(to_crlf(old), to_crlf(new)), (old.to_owned(), to_crlf(new))]
    } else {
        [
            (old.to_owned(), new.to_owned()),
            (to_crlf(old), to_crlf(new)),
        ]
    };
    for (old_text, new_text) in tries {
        let Some((after, at)) = exact_edit(before, &old_text, &new_text, all, whole)? else {
            continue;
        };
        // Lines found partway through another line, as `x = 1\n` at the end of
        // `max = 1`, while the line meant has spaces at its end that read_file does not
        // show: which one is meant is asked rather than guessed.
        if !all && !whole && old_text.contains('\n') && !starts_line(before, at) {
            let line = line_of(before, at);
            let lines = line_spans(before);
            let (wanted, _) = wanted_lines(old);
            let elsewhere = matching_lines(before, &lines, &wanted, |line, want| {
                line.trim_end() == want.trim_end()
            });
            if let Some(other) = elsewhere.into_iter().find(|&other| other + 1 != line)
                && !wanted.iter().all(|line| line.trim().is_empty())
            {
                return Err(tf!(
                    "old_text 匹配 2 处：第 {} 行的中间，以及忽略行尾空白后的第 {} 行；请补充唯一上下文",
                    "old_text matches 2 places: partway through line {}, and at line {} when spaces at line ends are ignored; add context to make it unique",
                    line,
                    other + 1
                ));
            }
        }
        return Ok(after);
    }
    let old = old.replace("\r\n", "\n");
    let new = new.replace("\r\n", "\n");
    if let Some(after) = loose_edit(before, &old, &new, all)? {
        return Ok(after);
    }
    let Some((first, plain_old)) = without_line_numbers(&old) else {
        return Err(missing(before, &old));
    };
    if plain_old.trim().is_empty() {
        return Err(t!(
            "old_text 去掉行号后是空的；请写出要替换的原文",
            "old_text is empty without its line numbers; give the text to replace"
        )
        .into());
    }
    let plain_new = match without_line_numbers(&new) {
        Some((_, plain)) => plain,
        None if new
            .split('\n')
            .any(|line| without_line_numbers(line).is_some()) =>
        {
            return Err(t!(
                "old_text 带着 read_file 的行号，new_text 却只有部分行带行号；请去掉行号重写两者",
                "old_text has read_file's line numbers but only some lines of new_text do; write both again without them"
            )
            .into());
        }
        None => new,
    };
    // The numbers say which lines are meant, unless every match is.
    if !all
        && by_number
        && let Some(after) = edit_at_line(before, first, &plain_old, &plain_new)
    {
        return Ok(after);
    }
    // The numbers are from an earlier read and the lines may have moved since; numbered
    // text is whole lines, so only whole lines match.
    if let Some(after) = loose_edit(before, &plain_old, &plain_new, all)? {
        return Ok(after);
    }
    Err(missing(before, &plain_old))
}

/// `old` replaced where it is in `before` exactly, with where the first match starts;
/// `None` when it is not there. With `whole`, only where a line starts.
fn exact_edit(
    before: &str,
    old: &str,
    new: &str,
    all: bool,
    whole: bool,
) -> Result<Option<(String, usize)>, String> {
    let found: Vec<usize> = occurrences(before, old)
        .into_iter()
        .filter(|&at| !whole || starts_line(before, at))
        .collect();
    match found.len() {
        0 => Ok(None),
        count if count > 1 && !all => Err(tf!(
            "old_text 匹配 {count} 处，请补充唯一上下文或设置 replace_all",
            "old_text matches {count} places; add context to make it unique or set replace_all"
        )),
        _ => {
            let mut after = String::with_capacity(before.len() + new.len());
            let mut copied = 0;
            // A match that overlaps an earlier one is left for it.
            for &at in &found {
                if at < copied {
                    continue;
                }
                after.push_str(&before[copied..at]);
                after.push_str(new);
                copied = at + old.len();
                // Said before it is built whole: a short text put for each of many
                // matches can come to far more than memory holds.
                if after.len() > MAX_FILE_BYTES {
                    return Err(too_large_after());
                }
            }
            after.push_str(&before[copied..]);
            Ok(Some((after, found[0])))
        }
    }
}

/// Where `pattern` is found in `text`, overlapping places too: `}\n}\n` is in
/// `}\n}\n}\n` twice, which counting only whole matches takes for once, so the edit
/// would land on the first without a word.
fn occurrences(text: &str, pattern: &str) -> Vec<usize> {
    let Some(step) = pattern.chars().next().map(char::len_utf8) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    let mut start = 0;
    while let Some(at) = text[start..].find(pattern) {
        found.push(start + at);
        start += at + step;
    }
    found
}

/// Whether `at` in `text` is where a line starts, or after only its indent.
fn starts_line(text: &str, at: usize) -> bool {
    let line = text[..at].rsplit('\n').next().unwrap_or_default();
    line.chars().all(|c| c == ' ' || c == '\t')
}

/// The number of the line `at` in `text` is on, from 1.
fn line_of(text: &str, at: usize) -> usize {
    text[..at].matches('\n').count() + 1
}

/// `text` without the `N: ` that `read_file` puts before each line, when every line
/// that has text starts with one and the numbers count up one at a time; with the
/// first number.
fn without_line_numbers(text: &str) -> Option<(u64, String)> {
    let mut first = None;
    let mut expected: Option<u64> = None;
    let mut lines = Vec::new();
    for line in text.split('\n') {
        let digits = line.bytes().take_while(u8::is_ascii_digit).count();
        let rest = &line[digits..];
        let rest = rest
            .strip_prefix(": ")
            .or_else(|| rest.strip_prefix(':').filter(|rest| rest.trim().is_empty()));
        let (Some(rest), Ok(number)) = (rest, line[..digits].parse::<u64>()) else {
            if line.trim().is_empty() {
                lines.push(line);
                continue;
            }
            return None;
        };
        if expected.is_some_and(|expected| expected != number) {
            return None;
        }
        first.get_or_insert(number);
        expected = Some(number.checked_add(1)?);
        lines.push(rest);
    }
    first.map(|first| (first, lines.join("\n")))
}

/// The lines of `old`, without the newline that ends the last one.
fn wanted_lines(old: &str) -> (Vec<&str>, bool) {
    let whole = old.ends_with('\n');
    let mut wanted: Vec<&str> = old.split('\n').collect();
    if whole {
        wanted.pop();
    }
    (wanted, whole)
}

/// `new` in the line endings of the line at `span`, or of the file for a last line
/// without one.
fn ending_of(before: &str, span: (usize, usize, usize), new: &str) -> String {
    let crlf = if span.1 == span.2 {
        uses_crlf(before)
    } else {
        before[span.1..span.2].starts_with('\r')
    };
    if crlf { to_crlf(new) } else { new.to_owned() }
}

/// The lines from line `first` (counted from 1) replaced, when they read as `old` with
/// spaces at line ends left out.
fn edit_at_line(before: &str, first: u64, old: &str, new: &str) -> Option<String> {
    let lines = line_spans(before);
    let (wanted, whole) = wanted_lines(old);
    let start = usize::try_from(first).ok()?.checked_sub(1)?;
    let spans = lines.get(start..start.checked_add(wanted.len())?)?;
    let same = spans
        .iter()
        .zip(&wanted)
        .all(|(span, want)| before[span.0..span.1].trim_end() == want.trim_end());
    if !same {
        return None;
    }
    let last = spans[spans.len() - 1];
    Some(format!(
        "{}{}{}",
        &before[..spans[0].0],
        ending_of(before, spans[0], new),
        &before[if whole { last.2 } else { last.1 }..]
    ))
}

/// The most lines `read_file` shows at once, and as many as it does where no number is
/// given.
const MAX_LINES: u64 = 2_000;

/// How much of one line a page shows. Minified code or data on one line would fill it on
/// its own: a longer line is read in parts, each small enough to be sent to the model
/// whole.
const PART_BYTES: usize = 8 * 1024;

/// A page of a file: its lines as they are shown, each with its number.
struct Page {
    lines: Vec<String>,
    /// The line to go on from, and how far into it where the page ends within one.
    next: (u64, usize),
    /// Whether it stopped at the most a result holds.
    full: bool,
    /// Whether a line is shown in part.
    parts: bool,
}

/// The page of `text` from line `start` on, at most `count` lines and 64 KiB. `offset`
/// is how far into its first line to begin.
fn page(text: &str, start: u64, offset: usize, count: u64) -> Page {
    let boundary = |line: &str, at: usize| {
        let mut at = at.min(line.len());
        while !line.is_char_boundary(at) {
            at -= 1;
        }
        at
    };
    let mut page = Page {
        lines: Vec::new(),
        next: (start, 0),
        full: false,
        parts: false,
    };
    let mut size = 0;
    let skipped = usize::try_from(start - 1).unwrap_or(usize::MAX);
    for (at, line) in text.lines().enumerate().skip(skipped).take(count as usize) {
        let number = at as u64 + 1;
        let from = match page.lines.is_empty() {
            true => boundary(line, offset),
            false => 0,
        };
        let to = boundary(line, from.saturating_add(PART_BYTES));
        let mut shown = format!("{number}: ");
        if from > 0 {
            shown += &format!("[… {from} bytes before …] ");
        }
        shown += &line[from..to];
        let left = line.len() - to;
        if left > 0 {
            shown += &format!(" …[{left} more bytes on this line; line_offset {to} goes on]");
        }
        size += shown.len() + 1;
        if size > MAX_OUTPUT_BYTES && !page.lines.is_empty() {
            page.full = true;
            break;
        }
        page.lines.push(shown);
        page.parts |= from > 0 || left > 0;
        page.next = match left {
            0 => (number + 1, 0),
            _ => (number, to),
        };
        // Reading on in a line, the lines after it wait for its end.
        if from > 0 && left > 0 {
            break;
        }
    }
    page
}

/// Text shown back to the model from the file: at most this many bytes.
const SHOWN_BYTES: usize = 4096;

/// An edit whose `old` is not in `before` as written. Models often get the whitespace
/// at the ends of lines wrong, so whole lines that match with it left out are replaced,
/// each in the line endings of the lines it replaces; `None` when no lines match so.
fn loose_edit(before: &str, old: &str, new: &str, all: bool) -> Result<Option<String>, String> {
    let lines = line_spans(before);
    let (wanted, whole) = wanted_lines(old);
    if wanted.iter().all(|line| line.trim().is_empty()) {
        return Ok(None);
    }
    let mut starts = matching_lines(before, &lines, &wanted, |line, want| {
        line.trim_end() == want.trim_end()
    });
    if starts.len() > 1 && !all {
        return Err(tf!(
            "old_text 忽略行尾空白后匹配 {} 处，请补充唯一上下文或设置 replace_all",
            "old_text matches {} places when spaces at line ends are ignored; add context to make it unique or set replace_all",
            starts.len()
        ));
    }
    if starts.is_empty() {
        return Ok(None);
    }
    // Matches that overlap an earlier one are left for it.
    let mut next = 0;
    starts.retain(|&start| {
        let free = start >= next;
        if free {
            next = start + wanted.len();
        }
        free
    });
    let mut after = String::with_capacity(before.len() + new.len());
    let mut copied = 0;
    for start in starts {
        let last = lines[start + wanted.len() - 1];
        after.push_str(&before[copied..lines[start].0]);
        after.push_str(&ending_of(before, lines[start], new));
        copied = if whole { last.2 } else { last.1 };
        if after.len() > MAX_FILE_BYTES {
            return Err(too_large_after());
        }
    }
    after.push_str(&before[copied..]);
    Ok(Some(after))
}

/// Where the lines of `before` read as `wanted`, by `same`.
fn matching_lines(
    before: &str,
    lines: &[(usize, usize, usize)],
    wanted: &[&str],
    same: fn(&str, &str) -> bool,
) -> Vec<usize> {
    (0..lines.len().saturating_sub(wanted.len().saturating_sub(1)))
        .filter(|&start| {
            wanted.iter().enumerate().all(|(offset, want)| {
                lines
                    .get(start + offset)
                    .is_some_and(|span| same(&before[span.0..span.1], want))
            })
        })
        .collect()
}

/// Characters that read like a plain space, quote or ASCII sign without being one.
fn look_alike(c: char) -> bool {
    matches!(
        c,
        '\u{a0}'
            | '\u{2007}'
            | '\u{202f}'
            | '\u{3000}'
            | '\u{200b}'
            | '\u{feff}'
            | '\u{2018}'
            | '\u{2019}'
            | '\u{201c}'
            | '\u{201d}'
            | '\t'
            | '\u{ff01}'..='\u{ff5e}'
    )
}

/// `line` with look-alike characters as the plain ones they look like, and runs of
/// spaces as one.
fn fold(line: &str) -> String {
    let plain = line.chars().filter_map(|c| match c {
        '\u{200b}' | '\u{feff}' => None,
        '\u{a0}' | '\u{2007}' | '\u{202f}' | '\u{3000}' | '\t' => Some(' '),
        '\u{2018}' | '\u{2019}' => Some('\''),
        '\u{201c}' | '\u{201d}' => Some('"'),
        '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0),
        c => Some(c),
    });
    let mut folded = String::new();
    for c in plain {
        if !(c == ' ' && (folded.is_empty() || folded.ends_with(' '))) {
            folded.push(c);
        }
    }
    folded.trim_end().to_owned()
}

/// Why `old` is not in `before`. Lines that match only with their indentation left out
/// are not guessed at: the error shows how they read in the file, so the next try can
/// copy them, and so does a first line found on its own.
fn missing(before: &str, old: &str) -> String {
    let not_found = || -> String {
        t!(
            "未找到 old_text，文件可能已变化，请重新读取",
            "old_text was not found; the file may have changed, read it again"
        )
        .into()
    };
    let lines = line_spans(before);
    let (wanted, _) = wanted_lines(old);
    if lines.is_empty() || wanted.iter().all(|line| line.trim().is_empty()) {
        return not_found();
    }
    let line = |index: usize| &before[lines[index].0..lines[index].1];
    let shown = |start: usize, count: usize| -> String {
        let end = (start + count).min(lines.len());
        let text = &before[lines[start].0..lines[end - 1].1];
        let mut cut = text.len().min(SHOWN_BYTES);
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        if cut < text.len() {
            format!("{}\n…", &text[..cut])
        } else {
            text.to_owned()
        }
    };
    let indented = matching_lines(before, &lines, &wanted, |line, want| {
        line.trim() == want.trim()
    });
    if let [start] = indented[..] {
        return tf!(
            "未找到 old_text 原文；忽略缩进后它在第 {}–{} 行。请按文件里的原样（包括缩进）重写 old_text：\n{}",
            "old_text was not found as written; with indentation ignored it is at lines {}–{}. Write old_text again exactly as the file has it, indentation included:\n{}",
            start + 1,
            start + wanted.len(),
            shown(start, wanted.len())
        );
    }
    // Characters that look alike but differ, which reading the file again does not
    // show: a no-break or full-width space, curly quotes, full-width punctuation.
    let folded = matching_lines(before, &lines, &wanted, |line, want| {
        fold(line) == fold(want)
    });
    if let [start] = folded[..] {
        let file: std::collections::BTreeSet<char> = (start..start + wanted.len())
            .flat_map(|index| line(index).chars())
            .filter(|c| look_alike(*c))
            .collect();
        let given: std::collections::BTreeSet<char> = wanted
            .iter()
            .flat_map(|line| line.chars())
            .filter(|c| look_alike(*c))
            .collect();
        let named = |chars: std::collections::BTreeSet<&char>| {
            chars
                .into_iter()
                .map(|c| format!("U+{:04X}", *c as u32))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let (only_file, only_given) = (
            named(file.difference(&given).collect()),
            named(given.difference(&file).collect()),
        );
        if !only_file.is_empty() || !only_given.is_empty() {
            return tf!(
                "未找到 old_text 原文；它在第 {}–{} 行，但有看起来一样、编码不同的字符。文件里有：{}；old_text 里有：{}。请按文件里的字符重写 old_text（在 JSON 里写成 \\u00a0 这样的转义）。",
                "old_text was not found as written; it is at lines {}–{}, but with characters that look alike and differ. The file has: {}; old_text has: {}. Write old_text again with the file's characters (escaped in the JSON, as \\u00a0).",
                start + 1,
                start + wanted.len(),
                if only_file.is_empty() {
                    "-"
                } else {
                    &only_file
                },
                if only_given.is_empty() {
                    "-"
                } else {
                    &only_given
                }
            );
        }
    }
    // The first line that says something, found once on its own: show what follows it.
    if let Some((offset, first)) = wanted
        .iter()
        .enumerate()
        .find(|(_, want)| want.trim().chars().count() >= 4)
    {
        let hits: Vec<usize> = (0..lines.len())
            .filter(|&index| line(index).trim() == first.trim())
            .collect();
        if let [hit] = hits[..]
            && hit >= offset
        {
            return tf!(
                "未找到 old_text；它的第 {} 行在文件第 {} 行，但后面的内容不同。文件里那一段是：\n{}",
                "old_text was not found; its line {} is line {} of the file, but what follows differs. That part of the file reads:\n{}",
                offset + 1,
                hit + 1,
                shown(hit - offset, wanted.len())
            );
        }
    }
    not_found()
}

/// Each line of `text`: where it starts, where its text ends (before `\r\n` or `\n`),
/// and where the next line starts.
fn line_spans(text: &str) -> Vec<(usize, usize, usize)> {
    let mut spans = Vec::new();
    let mut start = 0;
    for (at, _) in text.match_indices('\n') {
        let end = if at > start && text.as_bytes()[at - 1] == b'\r' {
            at - 1
        } else {
            at
        };
        spans.push((start, end, at + 1));
        start = at + 1;
    }
    if start < text.len() {
        spans.push((start, text.len(), text.len()));
    }
    spans
}

pub(super) fn execute(
    workspace: &Workspace,
    name: &str,
    args: &Value,
    changes: &mut Vec<FileChange>,
) -> Result<Value, String> {
    let relative = string(args, "path")?;
    let dir = workspace.dir()?;
    if name == "delete_file" {
        let path = workspace.locate_entry(&dir, relative, false)?;
        writable(&path)?;
        let metadata = dir
            .symlink_metadata(&path)
            .map_err(|_| t!("无法读取文件信息", "Cannot read the file information"))?;
        let link = is_entry_link(&metadata);
        if metadata.is_dir() && !link {
            return Err(t!(
                "请使用 delete_directory 删除目录",
                "Use delete_directory to delete a directory"
            )
            .into());
        }
        // A named pipe a command left has nothing in it to keep.
        let file = metadata.is_file();
        let before = file.then(|| read_text(&dir, &path).ok()).flatten();
        // What undo cannot put back is copied first, to be had for a while.
        let mut keeper = super::kept::Keeper::new(&workspace.root);
        if before.is_none() && file {
            keeper.keep(&dir, &path);
        }
        // A Windows directory symlink is removed as a directory.
        dir.remove_file(&path)
            .or_else(|error| {
                if link {
                    dir.remove_dir(&path)
                } else {
                    Err(error)
                }
            })
            .map_err(|_| {
                // Still there, so its copy is not needed.
                keeper.discard();
                t!("无法删除文件", "Cannot delete the file")
            })?;
        let mut output = json!({"path":relative,"deleted":true});
        match before {
            Some(before) => changes.push(FileChange {
                path: relative.into(),
                before: Some(before),
                after: String::new(),
            }),
            // A binary or large file is not put back by undo; a copy may be kept.
            None if !link => output["not_undoable"] = json!(1),
            None => {}
        }
        kept_note(&mut output, &keeper);
        return Ok(output);
    }
    // A path ending in a separator names a folder, whether or not its folder is there.
    if name == "write_file" && relative.ends_with(['/', '\\']) {
        return Err(t!(
            "write_file 需要文件路径，不能以 / 结尾",
            "write_file needs a file path, not one ending in /"
        )
        .into());
    }
    let path = match workspace.locate(&dir, relative, name == "write_file") {
        Err(error) if name == "write_file" => {
            // Folders missing on the way to a new file are made first, as
            // create_directory would make them; only for a write that can go through,
            // so a failed one leaves nothing behind.
            if string(args, "content")?.len() > MAX_FILE_BYTES {
                return Err(t!(
                    "单次写入不能超过 1 MiB",
                    "A single write cannot exceed 1 MiB"
                )
                .into());
            }
            let parent = Path::new(relative)
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .ok_or_else(|| error.clone())?;
            let tree = workspace
                .locate_tree(&dir, &parent.to_string_lossy())
                .map_err(|_| error.clone())?;
            if dir.symlink_metadata(&tree).is_ok() {
                return Err(error);
            }
            writable(&tree)?;
            dir.create_dir_all(&tree).map_err(|failure| {
                denied(
                    &failure,
                    &tf!(
                        "创建目录失败：{failure}",
                        "Failed to create the directory: {failure}"
                    ),
                )
            })?;
            workspace.locate(&dir, relative, true)?
        }
        located => located?,
    };
    if name != "read_file" {
        writable(&path)?;
    }
    let exists = match dir.metadata(&path) {
        Ok(metadata) if metadata.is_dir() => {
            return Err(tf!(
                "{relative} 是目录，不是文件；要看其中的内容请用 list_directory",
                "{relative} is a directory, not a file; list_directory shows what it holds"
            ));
        }
        Ok(metadata) if !metadata.is_file() => {
            return Err(t!("只能操作普通文件", "Only regular files can be operated on").into());
        }
        Ok(_) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => {
            return Err(denied(
                &error,
                t!("无法读取文件信息", "Cannot read the file information"),
            ));
        }
    };
    if name == "read_file" {
        let pdf = path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"));
        let office = crate::office::kind(&path.to_string_lossy());
        let mut encoding = None;
        let text = if pdf || office.is_some() {
            document_text(&dir, &workspace.root.join(&path), &path, office)?.to_string()
        } else {
            // Read in pages, a long log is read whole.
            let bytes = read_long(&dir, &path)?;
            let decoded = std::str::from_utf8(&bytes)
                .is_err()
                .then(|| crate::platform::encoding::decode(&bytes))
                .flatten();
            match decoded {
                Some((text, name)) => {
                    encoding = Some(name);
                    text
                }
                None => text(bytes)?,
            }
        };
        let start = super::number(args, "start_line").unwrap_or(1).max(1);
        let offset = super::number(args, "line_offset").unwrap_or(0);
        let count = super::number(args, "line_count").map(|count| count.clamp(1, MAX_LINES));
        let mut left_out = 0;
        let whole = text.len();
        let text = if crate::office::notebook::notebook(&path.to_string_lossy()) {
            let (compact, changed) = crate::office::notebook::compact(&text);
            left_out = changed;
            compact
        } else {
            text
        };
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let total = text.lines().count();
        let offset = usize::try_from(offset).unwrap_or(usize::MAX);
        let Page {
            lines,
            next: (next, within),
            full,
            parts,
        } = page(text, start, offset, count.unwrap_or(MAX_LINES));
        let mut page = json!({"content":lines.join("\n"),"total_lines":total,"start_line":start});
        let mut notes = Vec::new();
        if total == 0 {
            notes.push("The file is empty.".to_owned());
        } else if start > total as u64 {
            notes.push(format!(
                "start_line {start} is past the end; the last line is {total}."
            ));
        }
        if full {
            page["page_cut"] = json!("This page stopped at 64 KiB; next_page_arguments goes on.");
        }
        if uses_crlf(text) {
            page["line_endings"] = json!("crlf");
        }
        if let Some(kind) = document(&path) {
            notes.push(format!(
                "This is the text of {kind}, taken out by Janus: edit_file and write_file cannot change the document itself."
            ));
        }
        if left_out > 0 {
            page["notebook"] = json!(if whole > MAX_FILE_BYTES {
                "Pictures and other base64 outputs, and very long outputs, are left out of this view as [… left out] notes. The notebook is larger than edit_file and write_file take, so change it with a script through run_command, such as Python's json module, which keeps what is left out here."
            } else {
                "Pictures and other base64 outputs, and very long outputs, are left out of this view as [… left out] notes. Change the notebook with edit_file on the lines shown; write_file from this view would lose what is left out."
            });
        }
        if parts {
            page["long_lines"] = json!(
                "A line over 8 KiB is shown in part; its number as start_line with the line_offset named there goes on in it. search_files shows the part around a match."
            );
        }
        if let Some(encoding) = encoding {
            page["encoding"] = json!(encoding);
            notes.push(match encoding {
                "UTF-8" => "A few bytes are not valid UTF-8, such as a character cut off at the end, and are shown as U+FFFD; edit_file and write_file would not keep them.".to_owned(),
                _ => format!(
                    "Decoded from {encoding}. edit_file and write_file work in UTF-8: convert the file with a command first if it must keep {encoding}."
                ),
            });
        }
        if !notes.is_empty() {
            page["note"] = json!(notes.join(" "));
        }
        if within > 0 || next <= total as u64 {
            let mut arguments = json!({"path":relative,"start_line":next});
            if within > 0 {
                arguments["line_offset"] = json!(within);
            }
            if let Some(count) = count {
                arguments["line_count"] = json!(count);
            }
            page["next_page_arguments"] = arguments;
        }
        return Ok(page);
    }
    let before = exists.then(|| read_text(&dir, &path));
    let known = before
        .as_ref()
        .and_then(|before| before.as_ref().ok())
        .map(String::as_str);
    // The encoding a file written over was in, when it was not UTF-8.
    let mut was = None;
    let after = if name == "edit_file" {
        let text = match &before {
            Some(Ok(text)) => text,
            Some(Err(error)) => {
                return Err(match document(&path) {
                    Some(kind) => tf!(
                        "这是{}：read_file 只能取出其中的文字，不能当作文本编辑",
                        "This is {}: read_file shows only its text, which cannot be edited as text",
                        kind
                    ),
                    None => tf!(
                        "文件不能作为文本编辑：{}",
                        "The file cannot be edited as text: {}",
                        error
                    ),
                });
            }
            None => {
                return Err(t!(
                    "文件不存在；创建文件请用 write_file",
                    "The file does not exist; use write_file to create it"
                )
                .into());
            }
        };
        with_mark(text, |body| edited(body, args))?
    } else {
        let append = flag(args, "append");
        // Text added to a file in another encoding, or to one shown only in part, would
        // leave it in two encodings or out of step with what the model saw.
        if append && let Some(Err(error)) = &before {
            return Err(tf!(
                "只能在 1 MiB 以内的 UTF-8 文本文件末尾追加：{}",
                "Text can only be appended to a UTF-8 text file of at most 1 MiB: {}",
                error
            ));
        }
        // The start of a file read_text cannot take, for its line endings and mark.
        let head = match before {
            Some(Err(_)) => read_head(&dir, &path),
            _ => Vec::new(),
        };
        // The encoding the file was in, which read_file decoded: what replaces it is
        // UTF-8, as the result says.
        was = match head.starts_with(&[0xff, 0xfe]) || head.starts_with(&[0xfe, 0xff]) {
            true => Some("UTF-16"),
            false => crate::platform::encoding::decode(&head).map(|(_, name)| name),
        }
        .filter(|name| *name != "UTF-8");
        // A document read_file shows as its text, such as RTF or an email, which is text
        // itself: written over with what was shown, it would lose all but its words.
        if let Some(text) = known
            && let Some(kind) = crate::office::kind(&path.to_string_lossy())
            && kind.holds(text.as_bytes())
            && let Some(kind) = document(&path)
        {
            return Err(tf!(
                "{} 是{}，read_file 显示的是从中取出的文字，write_file 会把它换成这些纯文本；请写到新文件，确实要替换时先用 delete_file 删除它",
                "{} is {}, which read_file shows as the text taken out of it: write_file would replace it with that plain text; write a new file instead, or delete_file it first if replacing it is really meant",
                relative,
                kind
            ));
        }
        // Over 1 MiB, read_file shows it only in part and edit_file does not take it:
        // rewritten from what the model remembers, it could not be put back.
        let large = || {
            dir.metadata(&path)
                .is_ok_and(|metadata| metadata.len() > MAX_FILE_BYTES as u64)
                .then(|| t!("超过 1 MiB 的文件", "a file over 1 MiB"))
        };
        if before.as_ref().is_some_and(Result::is_err)
            && let Some(kind) = document(&path)
                .or_else(|| {
                    (head.contains(&0) && was.is_none()).then(|| t!("二进制文件", "a binary file"))
                })
                .or_else(large)
        {
            return Err(tf!(
                "{} 是{}，write_file 会把它换成纯文本，无法撤销；请写到新文件，确实要替换时先用 delete_file 删除它",
                "{} is {}: write_file would replace it with plain text, which cannot be undone; write a new file instead, or delete_file it first if replacing it is really meant",
                relative,
                kind
            ));
        }
        let content = string(args, "content")?;
        let crlf = known.map_or_else(|| crlf_bytes(&head), uses_crlf);
        let mark = known.map_or_else(
            || head.starts_with(b"\xef\xbb\xbf"),
            |text| text.starts_with('\u{feff}'),
        );
        let mut after = match args.get("line_endings").and_then(Value::as_str) {
            Some("lf") => content.replace("\r\n", "\n"),
            Some("crlf") => to_crlf(content),
            _ if crlf => to_crlf(content),
            _ => content.to_owned(),
        };
        if append && let Some(text) = known {
            // Text added to a file whose last line has no line break starts a line of
            // its own: glued on, `return 1` and `def b():` became one line, and
            // read_file, which shows lines without their breaks, never said so.
            if !text.trim_start_matches('\u{feff}').is_empty()
                && !text.ends_with('\n')
                && !after.is_empty()
                && !after.starts_with('\n')
                && !after.starts_with("\r\n")
            {
                after.insert_str(0, if crlf { "\r\n" } else { "\n" });
            }
            after.insert_str(0, text);
            if after.len() > MAX_FILE_BYTES {
                return Err(t!(
                    "追加后文件会超过 1 MiB",
                    "The file would exceed 1 MiB with this appended"
                )
                .into());
            }
        } else if mark && !after.starts_with('\u{feff}') {
            // A byte order mark, which Windows PowerShell 5 needs to read UTF-8
            // scripts, stays.
            after.insert(0, '\u{feff}');
        }
        after
    };
    let parent = path.parent().unwrap_or(Path::new("."));
    if !dir.is_dir(crate::workspace::paths::here(parent)) {
        return Err(t!(
            "父目录不存在，请先使用 create_directory",
            "The parent directory does not exist; use create_directory first"
        )
        .into());
    }
    // What a file undo cannot put back held is copied first, to be had for a while.
    let mut keeper = super::kept::Keeper::new(&workspace.root);
    if before.as_ref().is_some_and(Result::is_err) {
        keeper.keep(&dir, &path);
    }
    if let Err(error) = replace(&dir, &path, &after) {
        // Not written over, so its copy is not needed.
        keeper.discard();
        return Err(error);
    }
    let appended = after.len().saturating_sub(known.map_or(0, str::len));
    let before = match before {
        None => Some(None),
        Some(Ok(text)) => Some(Some(text)),
        Some(Err(_)) => None,
    };
    let mut written = json!({"path":relative,"written_bytes":after.len()});
    if name == "write_file" && flag(args, "append") {
        written["appended_bytes"] = json!(appended);
    }
    match before {
        Some(before) => changes.push(FileChange {
            path: relative.into(),
            before,
            after: after.clone(),
        }),
        // What a binary, large or non-UTF-8 file held is not put back by undo.
        None => written["not_undoable"] = json!(1),
    }
    kept_note(&mut written, &keeper);
    if let Some(was) = was {
        written["encoding"] = json!(format!("UTF-8, was {was}"));
    }
    if uses_crlf(&after) {
        written["line_endings"] = json!("crlf");
    }
    // A model that escaped its line breaks twice wrote one long line of `\n`s; it is
    // told, as nothing else would show it.
    // An edit only where it replaced lines: within one, `\n` is as likely an escape in
    // a string of the code.
    let text = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or_default();
    let given = match name {
        "edit_file" if text("old_text").contains('\n') => text("new_text"),
        "edit_file" => "",
        _ => text("content"),
    };
    let literal = given.matches("\\n").count();
    if literal >= 2 && !given.contains('\n') {
        written["note"] = json!(tf!(
            "写入的文字没有换行，却有 {literal} 处写成文字的 \\n。如果本意是换行，请用真正的换行重写（JSON 里写 \\n，不是 \\\\n）",
            "The text written has no line breaks but {literal} \\n written out as text. If line breaks were meant, write it again with real ones (\\n in the JSON, not \\\\n)"
        ));
    }
    Ok(written)
}
