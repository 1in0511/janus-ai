use super::{MAX_FILE_BYTES, files::read_text, string};
use crate::{domain::changes::FileChange, workspace::Workspace};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
};

pub(super) fn execute(
    workspace: &Workspace,
    name: &str,
    args: &Value,
    changes: &mut Vec<FileChange>,
) -> Result<Value, String> {
    let source = string(args, "source")?;
    let destination = string(args, "destination")?;
    let from = workspace.entry(source, false)?;
    let to = workspace.entry(destination, true)?;
    if fs::symlink_metadata(&to).is_ok() {
        return Err("目标已存在，不会覆盖".into());
    }
    if !to.parent().is_some_and(|p| p.is_dir()) {
        return Err("目标父目录不存在，请先创建".into());
    }
    if to.starts_with(&from) {
        return Err("目标不能位于源目录内部".into());
    }
    let metadata = fs::symlink_metadata(&from).map_err(|_| "无法读取源文件")?;
    let before = metadata.is_file().then(|| read_text(&from).ok()).flatten();
    if name == "move_path" {
        rename_exclusive(&from, &to).map_err(|error| format!("移动失败：{error}"))?;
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
    if !metadata.is_file() || crate::workspace::paths::is_link(&metadata) {
        return Err("copy_file 只复制普通文件；目录请使用命令工具".into());
    }
    if metadata.len() > 64 * MAX_FILE_BYTES as u64 {
        return Err("复制文件超过 64 MiB，请使用命令工具".into());
    }
    let mut input = fs::File::open(&from)
        .map_err(|_| "无法读取源文件")?
        .take(64 * MAX_FILE_BYTES as u64 + 1);
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&to)
        .map_err(|_| "无法创建目标文件")?;
    let result = (|| {
        let copied = std::io::copy(&mut input, &mut output).map_err(|_| "复制失败")?;
        output.flush().map_err(|_| "复制失败")?;
        if copied > 64 * MAX_FILE_BYTES as u64 {
            return Err("源文件在复制时增大，请重试");
        }
        fs::set_permissions(&to, metadata.permissions()).map_err(|_| "无法保留文件权限")?;
        Ok(copied)
    })();
    drop(output);
    let copied = match result {
        Ok(copied) => copied,
        Err(error) => {
            let _ = fs::remove_file(&to);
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

fn rename_exclusive(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let from = CString::new(from.as_os_str().as_bytes())?;
        let to = CString::new(to.as_os_str().as_bytes())?;
        // SAFETY: Both C strings are valid and live for the entire system call.
        #[cfg(target_os = "macos")]
        let result = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
        #[cfg(target_os = "linux")]
        let result = unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                from.as_ptr(),
                libc::AT_FDCWD,
                to.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if result == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
        let from: Vec<_> = from.as_os_str().encode_wide().chain([0]).collect();
        let to: Vec<_> = to.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: Both paths are NUL-terminated and live for the call.
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } != 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = (from, to);
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "此平台尚不支持无覆盖移动",
        ))
    }
}
