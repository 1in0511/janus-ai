use super::{
    MAX_FILE_BYTES, MAX_OUTPUT_BYTES, Stop,
    edit::{Places, edited, with_mark},
    flag,
    seen::Held,
    string,
};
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

/// Says in a tool's result where the copies of what undo cannot put back are kept, how
/// many of those files were not copied, and what either means for the user.
pub(super) fn kept_note(output: &mut Value, keeper: &super::kept::Keeper) {
    if let Some(place) = keeper.place() {
        output["kept_copies"] = json!(keeper.kept);
        output["kept_in"] = json!(place.to_string_lossy());
        output["kept_days"] = json!(super::kept::KEPT_FOR.as_secs() / 86_400);
        super::add_note(
            output,
            "kept_in holds copies, for kept_days days, of what undo cannot restore: tell the user if they may want it back.",
        );
    }
    if keeper.missed > 0 {
        output["not_kept"] = json!(keeper.missed);
        super::add_note(output, &super::kept::without_a_copy());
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
    stop: &Stop,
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
    stop.check()?;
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

/// Why a file that could not be read as text cannot be changed in part.
pub(super) fn not_text(path: &Path, why: &str) -> String {
    match document(path) {
        Some(kind) => tf!(
            "这是{kind}：read_file 只能取出其中的文字，不能当作文本编辑",
            "This is {kind}: read_file shows only its text, which cannot be edited as text"
        ),
        None => tf!(
            "文件不能作为文本编辑：{why}",
            "The file cannot be edited as text: {why}"
        ),
    }
}

/// What kind of document `path` is where it is text itself, `text`, as RTF and email are:
/// read_file shows the words in it, and written over with those it would lose the rest.
pub(super) fn shown_as_text(path: &Path, text: &str) -> Option<&'static str> {
    crate::office::kind(&path.to_string_lossy())
        .filter(|kind| kind.holds(text.as_bytes()))
        .and_then(|_| document(path))
}

/// Why such a document is not written over.
pub(super) fn keeps(name: &str, kind: &str) -> String {
    tf!(
        "{name} 是{kind}，read_file 显示的是从中取出的文字，写入会把它换成这些纯文本；请写到新文件，确实要替换时先用 delete_file 删除它",
        "{name} is {kind}, which read_file shows as the text taken out of it: writing over it would replace it with that plain text; write a new file instead, or delete_file it first if replacing it is really meant"
    )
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
    stage_like(dir, path, path, content)
}

/// `stage`, with the permissions of the file at `like` if that exists.
pub(super) fn stage_like(
    dir: &Dir,
    path: &Path,
    like: &Path,
    content: &str,
) -> Result<std::path::PathBuf, String> {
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
        if let Ok(metadata) = dir.metadata(like) {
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
pub(super) fn uses_crlf(text: &str) -> bool {
    let crlf = text.matches("\r\n").count();
    crlf > 0 && crlf * 2 >= text.matches('\n').count()
}

/// `text` with each `\n` not already after a `\r` turned into `\r\n`.
pub(super) fn to_crlf(text: &str) -> String {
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

/// Says of a file that was written over that the model had not seen what it held, and how
/// much that was; None where it had, or there was nothing. `undoable`: whether the user
/// can put it back.
pub(super) fn replaced_unseen(
    held: Held,
    lines: usize,
    bytes: usize,
    undoable: bool,
) -> Option<String> {
    let what = match held {
        _ if bytes == 0 => return None,
        Held::AsSeen => return None,
        Held::Changed => {
            "The file had changed since it was last read or written here, and this replaced it"
        }
        Held::NeverSeen => {
            "This replaced a file that had not been read with read_file in this session"
        }
    };
    Some(format!(
        "{what}: {lines} {}, {bytes} bytes. If that was not meant, tell the user{}.",
        if lines == 1 { "line" } else { "lines" },
        if undoable { ", who can undo it" } else { "" }
    ))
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

pub(super) fn execute(
    workspace: &Workspace,
    name: &str,
    args: &Value,
    changes: &mut Vec<FileChange>,
    stop: &Stop,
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
            document_text(&dir, &workspace.root.join(&path), &path, office, stop)?.to_string()
        } else {
            // Read in pages, a long log is read whole.
            let bytes = read_long(&dir, &path)?;
            workspace.seen.saw(&path, &bytes);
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
    let held = exists.then(|| read_small(&dir, &path));
    // What the file held, against what the model last saw of it, and how much that was.
    let seen = held.as_ref().and_then(|held| {
        let bytes = held.as_ref().ok()?;
        let breaks = bytes.iter().filter(|byte| **byte == b'\n').count();
        let lines = breaks + usize::from(!bytes.is_empty() && !bytes.ends_with(b"\n"));
        Some((workspace.seen.held(&path, bytes), lines, bytes.len()))
    });
    let before = held.map(|held| held.and_then(text));
    let known = before
        .as_ref()
        .and_then(|before| before.as_ref().ok())
        .map(String::as_str);
    // The encoding a file written over was in, when it was not UTF-8.
    let mut was = None;
    let mut places = Places::default();
    let after = if name == "edit_file" {
        let text = match &before {
            Some(Ok(text)) => text,
            Some(Err(error)) => {
                return Err(not_text(&path, error));
            }
            None => {
                return Err(t!(
                    "文件不存在；创建文件请用 write_file",
                    "The file does not exist; use write_file to create it"
                )
                .into());
            }
        };
        let edited = with_mark(text, |body| edited(body, args))?;
        places.add(&edited);
        edited.text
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
        if let Some(kind) = known.and_then(|text| shown_as_text(&path, text)) {
            return Err(keeps(relative, kind));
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
    let append = name == "write_file" && flag(args, "append");
    // An edit, or text added, says nothing of what else the file holds.
    let whole = name == "write_file" && !append;
    if whole || seen.is_none_or(|(held, ..)| held == Held::AsSeen) {
        workspace.seen.saw(&path, after.as_bytes());
    }
    let appended = after.len().saturating_sub(known.map_or(0, str::len));
    let unchanged = known == Some(after.as_str());
    let before = match before {
        None => Some(None),
        Some(Ok(text)) => Some(Some(text)),
        Some(Err(_)) => None,
    };
    let mut written = json!({"path":relative,"written_bytes":after.len()});
    if append {
        written["appended_bytes"] = json!(appended);
    }
    let mut notes = Vec::new();
    match &before {
        Some(Some(before)) if name == "edit_file" => places.tell(before, &after, &mut written),
        Some(Some(before)) if whole => {
            let (added, removed) = crate::domain::changes::line_counts(before, &after);
            written["lines_added"] = json!(added);
            written["lines_removed"] = json!(removed);
        }
        _ => {}
    }
    if whole && unchanged {
        notes.push("The file already held exactly this.".to_owned());
    } else if whole && let Some((held, lines, bytes)) = seen {
        notes.extend(replaced_unseen(held, lines, bytes, before.is_some()));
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
        notes.push(tf!(
            "写入的文字没有换行，却有 {literal} 处写成文字的 \\n。如果本意是换行，请用真正的换行重写（JSON 里写 \\n，不是 \\\\n）",
            "The text written has no line breaks but {literal} \\n written out as text. If line breaks were meant, write it again with real ones (\\n in the JSON, not \\\\n)"
        ));
    }
    for note in &notes {
        super::add_note(&mut written, note);
    }
    Ok(written)
}
