use std::{
    fs,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Debug)]
pub(crate) struct Workspace {
    pub root: PathBuf,
    pub network: crate::domain::settings::NetworkSettings,
}

impl Workspace {
    pub(crate) fn restore(path: Option<&Path>) -> Result<Option<Self>, String> {
        let Some(path) = path else {
            return Ok(None);
        };
        let workspace = Self::open(path)?;
        if workspace.root != path {
            return Err("工作区位置已发生变化，请重新选择".into());
        }
        Ok(Some(workspace))
    }

    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        if !path.is_absolute() {
            return Err("请选择完整的工作区目录".into());
        }
        let root = path
            .canonicalize()
            .map_err(|_| "工作区目录不存在或无法访问，请重新选择".to_string())?;
        if !root.is_dir() || fs::read_dir(&root).is_err() {
            return Err("工作区必须是可访问的文件夹".into());
        }
        Ok(Self {
            root,
            network: Default::default(),
        })
    }

    /// Workspace context for the tool loop's system frame; `context/prepare.rs` is the
    /// only consumer. It says where the workspace is and that paths are relative to it,
    /// and nothing more: tool availability travels in the request's own tool list, and
    /// the loop appends how to use `recall` and when a reply ends the request.
    ///
    /// The shell clause stays: the sandbox really does see a different path than tool
    /// arguments use, so a command built without it would be wrong.
    pub(crate) fn instructions(&self) -> String {
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        let shell = " The shell sees the workspace at /workspace: shell commands use POSIX paths, while tool arguments stay workspace-relative.";
        #[cfg(target_os = "macos")]
        let shell = "";
        format!(
            "You are an interactive assistant. Answer in the user's language. Your workspace is {}. Paths and command working directories are relative to this workspace.{shell}",
            self.root.display(),
        )
    }

    pub(super) fn resolve(&self, relative: &str, allow_new: bool) -> Result<PathBuf, String> {
        let relative = validate_relative(relative)?;
        let path = self.root.join(relative);
        let resolved = match fs::symlink_metadata(&path) {
            Ok(_) => path.canonicalize(),
            Err(error) if allow_new && error.kind() == std::io::ErrorKind::NotFound => {
                let mut ancestor = path.as_path();
                let mut missing = Vec::new();
                while !ancestor.try_exists().unwrap_or(false) {
                    missing.push(ancestor.file_name().ok_or("无效的文件名")?.to_owned());
                    ancestor = ancestor.parent().ok_or("无效的文件路径")?;
                    if fs::symlink_metadata(ancestor).is_ok_and(|entry| is_link(&entry))
                        && !ancestor.exists()
                    {
                        return Err("路径包含无法访问的符号链接".into());
                    }
                }
                ancestor.canonicalize().map(|mut parent| {
                    for name in missing.into_iter().rev() {
                        parent.push(name);
                    }
                    parent
                })
            }
            Err(error) => Err(error),
        }
        .map_err(|_| "路径不存在或无法访问；新文件的父目录必须已存在".to_string())?;
        if !resolved.starts_with(&self.root) {
            return Err("拒绝访问工作区以外的路径".into());
        }
        Ok(resolved)
    }

    // Entry operations unlink/rename a symlink itself, never its destination.
    pub(super) fn entry(&self, relative: &str, allow_new: bool) -> Result<PathBuf, String> {
        let raw = validate_relative(relative)?;
        let normalized: PathBuf = raw
            .components()
            .filter(|c| !matches!(c, Component::CurDir))
            .collect();
        let name = normalized.file_name().ok_or("不能修改或删除工作区根目录")?;
        let parent = normalized.parent().unwrap_or(Path::new(""));
        let parent = self.resolve(&parent.to_string_lossy(), allow_new)?;
        let path = parent.join(name);
        if !allow_new && fs::symlink_metadata(&path).is_err() {
            return Err("路径不存在或无法访问".into());
        }
        Ok(path)
    }
}

fn validate_relative(raw: &str) -> Result<&Path, String> {
    let path = Path::new(raw);
    for part in path.components() {
        match part {
            Component::Prefix(_) | Component::RootDir => {
                return Err("工具路径必须相对于工作区".into());
            }
            Component::ParentDir => {
                return Err("拒绝访问工作区以外的路径（不允许 ..）".into());
            }
            #[cfg(windows)]
            Component::Normal(name) if !valid_windows_name(&name.to_string_lossy()) => {
                return Err("Windows 文件名包含保留名称或字符".into());
            }
            _ => {}
        }
    }
    Ok(path)
}

#[cfg(windows)]
fn valid_windows_name(name: &str) -> bool {
    if name.ends_with(['.', ' '])
        || name
            .chars()
            .any(|c| c.is_control() || "<>:\"|?*".contains(c))
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end()
        .to_ascii_uppercase();
    let numbered_device = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        });
    !numbered_device
        && !matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
}

pub(super) fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
    }
    #[cfg(not(windows))]
    metadata.is_symlink()
}
