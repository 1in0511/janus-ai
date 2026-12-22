use super::{
    Stop,
    files::{kept_note, read_text},
    flag, string,
};
use crate::{
    domain::changes::FileChange,
    workspace::{
        Workspace,
        paths::{denied, is_entry_link, writable},
    },
};
use cap_std::fs::Dir;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// A folder deleted whole keeps at most this many of its text files for undo, and at
/// most this many bytes of them.
const KEPT_FILES: usize = 500;
const KEPT_BYTES: usize = 8 << 20;

pub(super) fn execute(
    workspace: &Workspace,
    name: &str,
    args: &Value,
    changes: &mut Vec<FileChange>,
    stop: &Stop,
) -> Result<Value, String> {
    let relative = match name {
        // The workspace root, where a model lists without naming a folder.
        "list_directory" => args.get("path").and_then(Value::as_str).unwrap_or("."),
        _ => string(args, "path")?,
    };
    let dir = workspace.dir()?;
    if name == "delete_directory" {
        let path = workspace.locate_entry(&dir, relative, false)?;
        writable(&path)?;
        if !dir
            .symlink_metadata(&path)
            .is_ok_and(|m| m.is_dir() && !is_entry_link(&m))
        {
            return Err(t!(
                "只能删除普通目录",
                "Only regular directories can be deleted"
            )
            .into());
        }
        let recursive = flag(args, "recursive");
        let (kept, left) = if recursive {
            kept_files(&dir, &path, relative, stop)
        } else {
            (Vec::new(), Vec::new())
        };
        // The files undo cannot put back are copied first, to be had for a while.
        let mut keeper = super::kept::Keeper::new(&workspace.root);
        for file in left.iter().take_while(|_| !stop.is_set()) {
            keeper.keep(&dir, file);
        }
        // Up to here nothing is gone; from here on the folder is deleted to the end.
        if let Err(stopped) = stop.check() {
            keeper.discard();
            return Err(stopped);
        }
        let removed = if recursive {
            dir.remove_dir_all(&path)
        } else {
            dir.remove_dir(&path)
        };
        // A delete that stopped part way still records the files it took.
        let failed = removed.is_err();
        changes.extend(
            kept.into_iter()
                .filter(|(path, _)| !failed || dir.symlink_metadata(path).is_err())
                .map(|(_, change)| change),
        );
        removed.map_err(|error| {
            let mut message = tf!(
                "删除目录失败：{error}",
                "Failed to delete the directory: {error}"
            );
            // Some files may be gone already; their copies are where the model can say.
            if let Some(place) = keeper.place() {
                message.push_str(&tf!(
                    "。删除前，其中 {} 个撤销无法恢复的文件已复制到 {}，保留 {} 天",
                    ". Before the delete, {} files in it that undo cannot restore were copied to {}, kept for {} days",
                    keeper.kept,
                    place.display(),
                    super::kept::KEPT_FOR.as_secs() / 86_400
                ));
            }
            message
        })?;
        let mut output = json!({"path":relative,"deleted":true});
        if !left.is_empty() {
            output["not_undoable"] = json!(left.len());
        }
        kept_note(&mut output, &keeper);
        return Ok(output);
    }
    if name == "create_directory" {
        // Every missing level is created inside the workspace.
        let path = workspace.locate_tree(&dir, relative)?;
        writable(&path)?;
        dir.create_dir_all(&path).map_err(|error| {
            denied(
                &error,
                &tf!(
                    "创建目录失败：{error}",
                    "Failed to create the directory: {error}"
                ),
            )
        })?;
        return Ok(json!({"path":relative,"created":true}));
    }
    let mut all = Vec::new();
    let offset = super::number(args, "offset").unwrap_or(0).min(100_000) as usize;
    let path = workspace.locate(&dir, relative, false)?;
    if dir.metadata(&path).is_ok_and(|metadata| metadata.is_file()) {
        return Err(tf!(
            "{relative} 是文件，不是目录；用 read_file 读取它",
            "{relative} is a file, not a directory; read_file reads it"
        ));
    }
    for entry in dir
        .read_dir(&path)
        .map_err(|error| denied(&error, t!("无法读取目录", "Cannot read the directory")))?
    {
        stop.check()?;
        if all.len() >= 100_000 {
            return Err(t!(
                "目录项目过多，请使用命令工具",
                "Too many directory entries; use the command tool"
            )
            .into());
        }
        let entry = entry.map_err(|_| t!("无法读取目录项", "Cannot read a directory entry"))?;
        let kind = entry.file_type().map_err(|_| {
            t!(
                "无法读取目录项类型",
                "Cannot read the type of a directory entry"
            )
        })?;
        all.push(json!({"name":entry.file_name().to_string_lossy(),"type":if kind.is_symlink() {"symlink"} else if kind.is_dir() {"directory"} else {"file"}}));
    }
    all.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    let total = all.len();
    let mut page = super::page::Page::of(200);
    for entry in all.into_iter().skip(offset) {
        if !page.add(entry) {
            break;
        }
    }
    let next = offset + page.entries.len();
    let mut result = json!({"entries":page.entries,"offset":offset,"total_entries":total,"truncated":next<total});
    if next < total {
        result["next_page_arguments"] = json!({"path":relative,"offset":next});
    }
    Ok(result)
}

/// The text files in the folder at `path`, as the changes deleting them makes, so undo
/// can write them back, and the others it holds: binary, too large or past the limits.
/// Links are left out, as their targets are not deleted.
fn kept_files(
    dir: &Dir,
    path: &Path,
    relative: &str,
    stop: &Stop,
) -> (Vec<(PathBuf, FileChange)>, Vec<PathBuf>) {
    let mut kept = Vec::new();
    let mut left = Vec::new();
    let mut bytes = 0;
    let mut folders = vec![(
        path.to_path_buf(),
        relative.trim_end_matches(['/', '\\']).to_owned(),
    )];
    while let Some((folder, shown)) = folders.pop() {
        let Ok(entries) = dir.read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            if stop.is_set() {
                return (kept, left);
            }
            let name = entry.file_name();
            let path: PathBuf = folder.join(&name);
            let shown = format!("{shown}/{}", name.to_string_lossy());
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => folders.push((path, shown)),
                Ok(kind) if kind.is_file() => {
                    let text = (kept.len() < KEPT_FILES && bytes < KEPT_BYTES)
                        .then(|| read_text(dir, &path).ok())
                        .flatten();
                    match text {
                        Some(text) => {
                            bytes += text.len();
                            kept.push((
                                path,
                                FileChange {
                                    path: shown,
                                    before: Some(text),
                                    after: String::new(),
                                },
                            ));
                        }
                        None => left.push(path),
                    }
                }
                _ => {}
            }
        }
    }
    (kept, left)
}

/// How many files the folder at `path` holds, at any depth, up to a limit; links are
/// not followed.
pub(super) fn count_files(dir: &Dir, path: &Path) -> usize {
    const LIMIT: usize = 100_000;
    let mut count = 0;
    let mut folders = vec![path.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = dir.read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => folders.push(folder.join(entry.file_name())),
                Ok(kind) if kind.is_file() => count += 1,
                _ => {}
            }
            if count >= LIMIT {
                return count;
            }
        }
    }
    count
}
