use super::{MAX_FILE_BYTES, MAX_OUTPUT_BYTES, flag, string};
use crate::{
    domain::changes::FileChange,
    workspace::{Workspace, paths::is_link},
};
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

pub(super) fn read_text(path: &Path) -> Result<String, String> {
    if !fs::metadata(path).is_ok_and(|metadata| metadata.is_file()) {
        return Err("只能读取普通文本文件".into());
    }
    let file = fs::File::open(path).map_err(|_| "无法打开文件")?;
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
    if bytes.contains(&0) {
        return Err("文件包含二进制数据".into());
    }
    String::from_utf8(bytes).map_err(|_| "文件不是 UTF-8 文本".into())
}

pub(super) fn replace(path: &Path, content: &str) -> Result<(), String> {
    use std::io::Write;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if content.len() > MAX_FILE_BYTES {
        return Err("单次写入不能超过 1 MiB".into());
    }
    let parent = path.parent().ok_or("无效的文件路径")?;
    let temporary = parent.join(format!(
        ".janus-write-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|_| "无法创建临时文件")?;
    let result = (|| {
        if let Ok(metadata) = fs::metadata(path) {
            fs::set_permissions(&temporary, metadata.permissions())
                .map_err(|_| "无法保留文件权限")?;
        }
        file.write_all(content.as_bytes())
            .map_err(|_| "无法写入文件")?;
        drop(file);
        fs::rename(&temporary, path).map_err(|_| "无法替换文件")
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map_err(str::to_owned)
}

pub(super) fn edited(before: &str, args: &Value) -> Result<String, String> {
    let old = string(args, "old_text")?;
    let new = string(args, "new_text")?;
    if old.is_empty() {
        return Err("old_text 不能为空；创建或完全替换文件请用 write_file".into());
    }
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
    if name == "delete_file" {
        let path = workspace.entry(relative, false)?;
        let metadata = fs::symlink_metadata(&path).map_err(|_| "无法读取文件信息")?;
        let link = is_link(&metadata);
        if !metadata.is_file() && !link {
            return Err("请使用 delete_directory 删除目录".into());
        }
        let before = (!link).then(|| read_text(&path).ok()).flatten();
        #[cfg(windows)]
        let directory_link = {
            use std::os::windows::fs::MetadataExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY;
            link && metadata.file_attributes() & FILE_ATTRIBUTE_DIRECTORY != 0
        };
        #[cfg(not(windows))]
        let directory_link = false;
        if directory_link {
            fs::remove_dir(&path)
        } else {
            fs::remove_file(&path)
        }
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
    let path = workspace.resolve(relative, name == "write_file")?;
    if path == workspace.root || (path.exists() && !path.is_file()) {
        return Err("只能操作普通文件".into());
    }
    if name == "read_file" {
        let text = read_text(&path)?;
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
    let before = path.exists().then(|| read_text(&path).ok());
    let after = if name == "edit_file" {
        edited(
            before
                .as_ref()
                .and_then(|x| x.as_deref())
                .ok_or("文件不是可编辑的 UTF-8 文本")?,
            args,
        )?
    } else {
        string(args, "content")?.to_owned()
    };
    if !path.parent().is_some_and(Path::is_dir) {
        return Err("父目录不存在，请先使用 create_directory".into());
    }
    replace(&path, &after)?;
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
