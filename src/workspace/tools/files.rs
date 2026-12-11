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
    let file = dir
        .open(path)
        .map_err(|error| denied(&error, "无法打开文件"))?;
    if !file.metadata().map_err(|_| "无法读取文件信息")?.is_file() {
        return Err("只能读取普通文本文件".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "无法读取文件")?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err("文件超过 1 MiB，请使用命令工具处理".into());
    }
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return Err("文件是 UTF-16 编码，可用 run_command 配合 iconv 读取或转换".into());
    }
    if bytes.contains(&0) {
        return Err("文件包含二进制数据".into());
    }
    String::from_utf8(bytes).map_err(|_| {
        "文件不是 UTF-8 文本（可能是 GBK 等其他编码），可用 run_command 配合 iconv 读取或转换"
            .into()
    })
}

/// A name for a temporary file next to `path`.
pub(super) fn staging(path: &Path) -> Result<std::path::PathBuf, String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let parent = path.parent().ok_or("无效的文件路径")?;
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
        return Err("单次写入不能超过 1 MiB".into());
    }
    let temporary = staging(path)?;
    let mut file = dir
        .open_with(&temporary, OpenOptions::new().write(true).create_new(true))
        .map_err(|error| denied(&error, "无法创建临时文件"))?;
    let result = (|| {
        if let Ok(metadata) = dir.metadata(path) {
            file.set_permissions(metadata.permissions())
                .map_err(|_| "无法保留文件权限")?;
        }
        file.write_all(content.as_bytes())
            .map_err(|_| "无法写入文件")?;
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
        denied(&error, "无法替换文件")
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
        return Err("old_text 不能为空；创建或完全替换文件请用 write_file".into());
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
        return Err("未找到 old_text，文件可能已变化，请重新读取".into());
    }
    if count > 1 && !flag(args, "replace_all") {
        return Err(format!(
            "old_text 匹配 {count} 处，请补充唯一上下文或设置 replace_all"
        ));
    }
    let after = if flag(args, "replace_all") {
        before.replace(old, new)
    } else {
        before.replacen(old, new, 1)
    };
    if after.len() > MAX_FILE_BYTES {
        return Err("修改后的文件超过 1 MiB".into());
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
            .map_err(|_| "无法读取文件信息")?;
        let link = is_entry_link(&metadata);
        if !metadata.is_file() && !link {
            return Err("请使用 delete_directory 删除目录".into());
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
            .map_err(|_| "无法删除文件")?;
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
        Ok(metadata) if !metadata.is_file() => return Err("只能操作普通文件".into()),
        Ok(_) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(denied(&error, "无法读取文件信息")),
    };
    if name == "read_file" {
        let text = read_text(&dir, &path)?;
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
            return Err("选取的文本超过 64 KiB，请减少 line_count".into());
        }
        let mut page =
            json!({"content":content.join("\n"),"total_lines":lines.len(),"start_line":start});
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
            before
                .as_ref()
                .and_then(|x| x.as_deref())
                .ok_or("文件不是可编辑的 UTF-8 文本")?,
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
        return Err("父目录不存在，请先使用 create_directory".into());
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
