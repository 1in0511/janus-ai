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

/// A regular UTF-8 text file in the workspace, at most 1 MiB.
pub(super) fn read_text(dir: &Dir, path: &Path) -> Result<String, String> {
    text(read_small(dir, path)?)
}

/// A regular file in the workspace, at most 1 MiB.
fn read_small(dir: &Dir, path: &Path) -> Result<Vec<u8>, String> {
    let file = dir
        .open(path)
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
            "文件是 UTF-16 编码，可用 run_command 配合 iconv 读取或转换",
            "The file is UTF-16 encoded; read or convert it with run_command and iconv"
        )
        .into());
    }
    if bytes.contains(&0) {
        return Err(t!("文件包含二进制数据", "The file contains binary data").into());
    }
    String::from_utf8(bytes).map_err(|_| {
        t!("文件不是 UTF-8 文本（可能是 GBK 等其他编码），可用 run_command 配合 iconv 读取或转换", "The file is not UTF-8 text (it may use another encoding such as GBK); read or convert it with run_command and iconv")
            .into()
    })
}

/// Largest PDF or Office file `read_file` takes, and most text it keeps from one.
const MAX_DOCUMENT_BYTES: u64 = 50 * 1024 * 1024;
const MAX_DOCUMENT_TEXT: usize = 8 * 1024 * 1024;

/// A PDF or Office file in the workspace, to be read as its text.
fn read_document(dir: &Dir, path: &Path) -> Result<Vec<u8>, String> {
    let file = dir
        .open(path)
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
                "PDF 已加密（打开时不要密码的 PDF 也可能加密），无法取出文字",
                "The PDF is encrypted (even PDFs that open without a password can be); its text cannot be taken out"
            ),
            crate::pdf::Problem::NoText => t!(
                "PDF 没有文字层（可能是扫描件）；能看图片时可以用 view_image 查看页面截图",
                "The PDF has no text layer (it may be a scan); with a model that takes images, view a picture of a page with view_image"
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

/// New content for a file that uses CRLF line endings keeps them.
fn matching_line_endings(before: Option<&str>, content: &str) -> String {
    if before.is_some_and(uses_crlf) {
        to_crlf(content)
    } else {
        content.to_owned()
    }
}

pub(super) fn edited(before: &str, args: &Value) -> Result<String, String> {
    let old = string(args, "old_text")?;
    let new = string(args, "new_text")?;
    if old.is_empty() {
        return Err(t!(
            "old_text 不能为空；创建或完全替换文件请用 write_file",
            "old_text cannot be empty; use write_file to create or fully replace a file"
        )
        .into());
    }
    // The model sees CRLF lines without their `\r`; match and write in the file's own
    // line endings.
    let (old, new) = if before.contains("\r\n") && !before.contains(old) {
        (to_crlf(old), to_crlf(new))
    } else if uses_crlf(before) {
        (old.to_owned(), to_crlf(new))
    } else {
        (old.to_owned(), new.to_owned())
    };
    let (old, new) = (old.as_str(), new.as_str());
    let count = before.matches(old).count();
    if count == 0 {
        return Err(t!(
            "未找到 old_text，文件可能已变化，请重新读取",
            "old_text was not found; the file may have changed, read it again"
        )
        .into());
    }
    if count > 1 && !flag(args, "replace_all") {
        return Err(tf!(
            "old_text 匹配 {count} 处，请补充唯一上下文或设置 replace_all",
            "old_text matches {count} places; add context to make it unique or set replace_all"
        ));
    }
    let after = if flag(args, "replace_all") {
        before.replace(old, new)
    } else {
        before.replacen(old, new, 1)
    };
    if after.len() > MAX_FILE_BYTES {
        return Err(t!("修改后的文件超过 1 MiB", "The modified file exceeds 1 MiB").into());
    }
    Ok(after)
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
        if !metadata.is_file() && !link {
            return Err(t!(
                "请使用 delete_directory 删除目录",
                "Use delete_directory to delete a directory"
            )
            .into());
        }
        let before = (!link).then(|| read_text(&dir, &path).ok()).flatten();
        // A Windows directory symlink is removed as a directory.
        dir.remove_file(&path)
            .or_else(|error| {
                if link {
                    dir.remove_dir(&path)
                } else {
                    Err(error)
                }
            })
            .map_err(|_| t!("无法删除文件", "Cannot delete the file"))?;
        if let Some(before) = before {
            changes.push(FileChange {
                path: relative.into(),
                before: Some(before),
                after: String::new(),
            });
        }
        return Ok(json!({"path":relative,"deleted":true}));
    }
    let path = workspace.locate(&dir, relative, name == "write_file")?;
    if name != "read_file" {
        writable(&path)?;
    }
    let exists = match dir.metadata(&path) {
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
            let bytes = read_small(&dir, &path)?;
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
        let start = args
            .get("start_line")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .max(1);
        let count = args
            .get("line_count")
            .and_then(Value::as_u64)
            .unwrap_or(200)
            .clamp(1, 400);
        let lines: Vec<_> = text.lines().collect();
        let content: Vec<_> = lines
            .iter()
            .enumerate()
            .skip((start - 1).min(usize::MAX as u64) as usize)
            .take(count as usize)
            .map(|(i, line)| format!("{}: {line}", i + 1))
            .collect();
        if content.iter().map(String::len).sum::<usize>() > MAX_OUTPUT_BYTES {
            return Err(t!(
                "选取的文本超过 64 KiB，请减少 line_count",
                "The selected text exceeds 64 KiB; reduce line_count"
            )
            .into());
        }
        let mut page =
            json!({"content":content.join("\n"),"total_lines":lines.len(),"start_line":start});
        if let Some(encoding) = encoding {
            page["encoding"] = json!(encoding);
            page["note"] = json!(format!(
                "Decoded from {encoding}. edit_file and write_file work in UTF-8: convert the file first (for example with iconv) if it must keep {encoding}."
            ));
        }
        let next = start.saturating_add(content.len() as u64);
        if next <= lines.len() as u64 {
            page["next_page_arguments"] =
                json!({"path":relative,"start_line":next,"line_count":count});
        }
        return Ok(page);
    }
    let before = exists.then(|| read_text(&dir, &path).ok());
    let after = if name == "edit_file" {
        edited(
            before.as_ref().and_then(|x| x.as_deref()).ok_or(t!(
                "文件不是可编辑的 UTF-8 文本",
                "The file is not editable UTF-8 text"
            ))?,
            args,
        )?
    } else {
        matching_line_endings(
            before.as_ref().and_then(|x| x.as_deref()),
            string(args, "content")?,
        )
    };
    let parent = path.parent().unwrap_or(Path::new("."));
    if !dir.is_dir(crate::workspace::paths::here(parent)) {
        return Err(t!(
            "父目录不存在，请先使用 create_directory",
            "The parent directory does not exist; use create_directory first"
        )
        .into());
    }
    replace(&dir, &path, &after)?;
    let before = match before {
        None => Some(None),
        Some(Some(text)) => Some(Some(text)),
        Some(None) => None,
    };
    if let Some(before) = before {
        changes.push(FileChange {
            path: relative.into(),
            before,
            after: after.clone(),
        });
    }
    Ok(json!({"path":relative,"written_bytes":after.len()}))
}
