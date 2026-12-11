use super::{MAX_FILE_BYTES, files::read_text, string};
use crate::{
    domain::changes::FileChange,
    workspace::{
        Workspace,
        paths::{denied, here, is_entry_link, writable},
    },
};
use cap_std::fs::{Dir, OpenOptions};
use serde_json::{Value, json};
use std::{
    io::{self, Read, Write},
    path::Path,
};

pub(super) fn execute(
    workspace: &Workspace,
    name: &str,
    args: &Value,
    changes: &mut Vec<FileChange>,
) -> Result<Value, String> {
    let source = string(args, "source")?;
    let destination = string(args, "destination")?;
    let dir = workspace.dir()?;
    let from = workspace.locate_entry(&dir, source, false)?;
    let to = workspace.locate_entry(&dir, destination, true)?;
    writable(&to)?;
    if name == "move_path" {
        writable(&from)?;
    }
    if dir.symlink_metadata(&to).is_ok() {
        return Err(t!(
            "目标已存在，不会覆盖",
            "The destination already exists and will not be overwritten"
        )
        .into());
    }
    if !dir.is_dir(here(to.parent().unwrap_or(Path::new("")))) {
        return Err(t!(
            "目标父目录不存在，请先创建",
            "The destination's parent directory does not exist; create it first"
        )
        .into());
    }
    if to.starts_with(&from) {
        return Err(t!(
            "目标不能位于源目录内部",
            "The destination cannot be inside the source directory"
        )
        .into());
    }
    let metadata = dir
        .symlink_metadata(&from)
        .map_err(|_| t!("无法读取源文件", "Cannot read the source file"))?;
    let before = metadata
        .is_file()
        .then(|| read_text(&dir, &from).ok())
        .flatten();
    if name == "move_path" {
        rename_exclusive(&dir, &from, &to)
            .map_err(|error| tf!("移动失败：{error}", "Move failed: {error}"))?;
        if let Some(text) = before {
            changes.push(FileChange {
                path: source.into(),
                before: Some(text.clone()),
                after: String::new(),
            });
            changes.push(FileChange {
                path: destination.into(),
                before: None,
                after: text,
            });
        }
        return Ok(json!({"source":source,"destination":destination,"moved":true}));
    }
    if !metadata.is_file() || is_entry_link(&metadata) {
        return Err(t!(
            "copy_file 只复制普通文件；目录请使用命令工具",
            "copy_file copies only regular files; use the command tool for directories"
        )
        .into());
    }
    if metadata.len() > 64 * MAX_FILE_BYTES as u64 {
        return Err(t!(
            "复制文件超过 64 MiB，请使用命令工具",
            "The file to copy exceeds 64 MiB; use the command tool"
        )
        .into());
    }
    let mut input = dir
        .open(&from)
        .map_err(|error| denied(&error, t!("无法读取源文件", "Cannot read the source file")))?
        .take(64 * MAX_FILE_BYTES as u64 + 1);
    let mut output = dir
        .open_with(&to, OpenOptions::new().write(true).create_new(true))
        .map_err(|error| {
            denied(
                &error,
                t!("无法创建目标文件", "Cannot create the destination file"),
            )
        })?;
    let result = (|| {
        let copied =
            io::copy(&mut input, &mut output).map_err(|_| t!("复制失败", "Copy failed"))?;
        output.flush().map_err(|_| t!("复制失败", "Copy failed"))?;
        if copied > 64 * MAX_FILE_BYTES as u64 {
            return Err(t!(
                "源文件在复制时增大，请重试",
                "The source file grew while being copied; try again"
            ));
        }
        output
            .set_permissions(metadata.permissions())
            .map_err(|_| t!("无法保留文件权限", "Cannot preserve the file permissions"))?;
        Ok(copied)
    })();
    drop(output);
    let copied = match result {
        Ok(copied) => copied,
        Err(error) => {
            let _ = dir.remove_file(&to);
            return Err(error.into());
        }
    };
    if let Some(text) = before {
        changes.push(FileChange {
            path: destination.into(),
            before: None,
            after: text,
        });
    }
    Ok(json!({"source":source,"destination":destination,"copied_bytes":copied}))
}

/// Rename `from` to `to` inside the workspace, failing if `to` already exists. Each
/// parent is opened as a directory inside the workspace first, so the rename itself only
/// looks up the two last names.
pub(super) fn rename_exclusive(dir: &Dir, from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use std::{ffi::CString, os::fd::AsRawFd, os::unix::ffi::OsStrExt};
        let parent = |path: &Path| dir.open_dir(here(path.parent().unwrap_or(Path::new(""))));
        let name = |path: &Path| {
            CString::new(path.file_name().unwrap_or_default().as_bytes())
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
        };
        let (from_dir, to_dir) = (parent(from)?, parent(to)?);
        let (from_name, to_name) = (name(from)?, name(to)?);
        // SAFETY: Both directory handles are open and both C strings are valid for the
        // entire system call.
        #[cfg(target_os = "macos")]
        let result = unsafe {
            libc::renameatx_np(
                from_dir.as_raw_fd(),
                from_name.as_ptr(),
                to_dir.as_raw_fd(),
                to_name.as_ptr(),
                libc::RENAME_EXCL,
            )
        };
        #[cfg(target_os = "linux")]
        let result = unsafe {
            libc::renameat2(
                from_dir.as_raw_fd(),
                from_name.as_ptr(),
                to_dir.as_raw_fd(),
                to_name.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
    // Elsewhere the existence check and the rename are two steps; both stay inside the
    // workspace.
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        if dir.symlink_metadata(to).is_ok() {
            return Err(io::Error::from(io::ErrorKind::AlreadyExists));
        }
        dir.rename(from, dir, to)
    }
}
