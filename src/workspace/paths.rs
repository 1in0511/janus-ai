use cap_std::{ambient_authority, fs::Dir};
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

/// `path` in `dir`, opened to read without waiting: a named pipe a command left where a
/// file was opens at once, to be told apart by its type, instead of waiting until
/// something writes to it.
pub(crate) fn open_to_read(dir: &Dir, path: &Path) -> io::Result<cap_std::fs::File> {
    let mut options = cap_std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    cap_std::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NONBLOCK);
    dir.open_with(path, &options)
}

/// As `open_to_read`, for a path outside any workspace.
pub(crate) fn open_any_to_read(path: &Path) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NONBLOCK);
    options.open(path)
}

#[derive(Clone, Debug)]
pub(crate) struct Workspace {
    pub root: PathBuf,
    pub network: crate::domain::settings::NetworkSettings,
    /// Where commands keep their home and caches from one command to the next, so that
    /// installed tools and downloaded packages stay; without it every command starts
    /// with an empty home.
    pub guest: Option<PathBuf>,
    /// Where snapshots taken around each command are kept, so its changes can be
    /// undone; without it they are not taken.
    pub snapshots: Option<PathBuf>,
    /// The chat's folder for what long commands print beyond the room of their results,
    /// to be read and searched later; without it only the start and the end are kept.
    pub outputs: Option<PathBuf>,
    /// What the model last saw of the files here.
    pub seen: super::tools::seen::Seen,
}

impl Workspace {
    pub(crate) fn restore(path: Option<&Path>) -> Result<Option<Self>, String> {
        let Some(path) = path else {
            return Ok(None);
        };
        let workspace = Self::open(path)?;
        if workspace.root != path {
            return Err(t!(
                "工作区位置已发生变化，请重新选择",
                "The workspace location has changed; select it again"
            )
            .into());
        }
        Ok(Some(workspace))
    }

    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        if !path.is_absolute() {
            return Err(t!(
                "请选择完整的工作区目录",
                "Select a complete workspace directory"
            )
            .into());
        }
        let root = path.canonicalize().map_err(|_| {
            t!(
                "工作区目录不存在或无法访问，请重新选择",
                "The workspace directory does not exist or cannot be accessed; select it again"
            )
            .to_string()
        })?;
        if !root.is_dir() || fs::read_dir(&root).is_err() {
            return Err(t!(
                "工作区必须是可访问的文件夹",
                "The workspace must be an accessible folder"
            )
            .into());
        }
        // Commands may write anywhere in the workspace, so one holding the home folder
        // would open `.ssh`, cloud keys and the shell's startup files to them.
        if janus::paths::home_directory()
            .and_then(|home| home.canonicalize().ok())
            .is_some_and(|home| home.starts_with(&root))
        {
            return Err(t!(
                "不能把主文件夹或包含它的文件夹作为工作区：命令可以改动工作区里的一切，包括 .ssh 和 shell 的启动文件。请选择其中的一个项目文件夹。",
                "The home folder, or a folder that holds it, cannot be a workspace: commands can change anything in a workspace, .ssh and the shell's startup files included. Choose a project folder inside it."
            )
            .into());
        }
        // A name in another encoding, as folders unpacked from an archive made on
        // Chinese Windows can have on Linux, cannot be saved with the chat or shown.
        if root.to_str().is_none() {
            return Err(t!(
                "文件夹路径里有无法识别的字符（不是 UTF-8），请把文件夹改个名再选",
                "The folder's path has characters that are not UTF-8; rename the folder and choose it again"
            )
            .into());
        }
        Ok(Self {
            root,
            network: Default::default(),
            guest: None,
            snapshots: None,
            outputs: None,
            seen: Default::default(),
        })
    }

    /// Workspace context for the tool loop's system frame; `context/prepare.rs` is the
    /// only consumer. It says where the workspace is and that paths are relative to it,
    /// and nothing more: tool availability travels in the request's own tool list, and
    /// the loop appends how to use `recall` and when a reply ends the request.
    ///
    /// The shell clause stays on Windows, where WSL really does see a different path than tool
    /// arguments use, so a command built without it would be wrong. So does the network
    /// clause: without it the model keeps retrying installs and downloads that cannot work.
    pub(crate) fn instructions(&self) -> String {
        #[cfg(target_os = "windows")]
        let shell = " The shell sees the workspace at /workspace: shell commands use POSIX paths, while tool arguments stay workspace-relative.";
        #[cfg(not(target_os = "windows"))]
        let shell = "";
        let shell = if self.network.native_commands() {
            " Commands run in Windows PowerShell on the user's computer, not in a POSIX shell: use PowerShell syntax and Windows paths."
        } else {
            shell
        };
        // Commands in Windows PowerShell cannot be kept off the network.
        let network = if self.network.offline_commands && !self.network.native_commands() {
            " Commands have no network access: only servers they start on this computer (localhost) are reachable, so do not try to download or install anything."
        } else {
            ""
        };
        let root = self.shown_root();
        format!(
            "You are an interactive assistant. Answer in the user's language. Your workspace is {root}. Paths and command working directories are relative to this workspace.{shell}{network}",
        )
    }

    /// The workspace's location as the model is told it: without the `\\?\` of a
    /// canonical Windows path, as the user and programs write it.
    fn shown_root(&self) -> String {
        let root = self.root.display().to_string();
        match root.strip_prefix(r"\\?\") {
            Some(rest) if !rest.starts_with("UNC") => rest.to_owned(),
            _ => root,
        }
    }

    /// Where a full path lies within the workspace, relative to it (`.` for the root).
    /// Models often copy a path in full, from the workspace's location they are told or
    /// from a command's output, so a path under that location, under the location on
    /// disk, or under /workspace, where the shell sees it, is taken as meant; `None` for
    /// a relative path or one elsewhere. Its parts are joined with `/` on every system,
    /// as a relative path given to a tool is written, so a change is recorded the same
    /// way however its path was given.
    pub(crate) fn inside(&self, raw: &str) -> Option<String> {
        let path = Path::new(raw);
        if !path.has_root() {
            return None;
        }
        let rest = path
            .strip_prefix(self.shown_root())
            .or_else(|_| path.strip_prefix(&self.root))
            .or_else(|_| path.strip_prefix("/workspace"))
            .ok()?;
        let parts: Vec<_> = rest
            .components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect();
        Some(if parts.is_empty() {
            ".".into()
        } else {
            parts.join("/")
        })
    }

    /// A tool path as the workspace takes it: relative, or a full path inside it taken
    /// as the path within it; a full path elsewhere is refused, naming the workspace.
    fn within<'a>(&self, raw: &'a str) -> Result<std::borrow::Cow<'a, str>, String> {
        if !Path::new(raw).has_root() {
            return Ok(raw.into());
        }
        self.inside(raw).map(Into::into).ok_or_else(|| {
            let shown = self.shown_root();
            tf!(
                "工具路径相对于工作区（{shown}），例如 src/main.rs；{raw} 不在工作区里",
                "Tool paths are relative to the workspace ({shown}), such as src/main.rs; {raw} is outside it"
            )
        })
    }

    /// The workspace as an open directory. File tools resolve and use every path through
    /// it, so the path is confined to the workspace at the moment of use: a directory
    /// swapped for a symlink to somewhere else between a check and the use leads to an
    /// error, never outside. A symlink that stays inside the workspace works as before.
    pub(super) fn dir(&self) -> Result<Dir, String> {
        Dir::open_ambient_dir(&self.root, ambient_authority()).map_err(|_| {
            t!(
                "工作区目录无法访问",
                "The workspace directory cannot be accessed"
            )
            .to_string()
        })
    }

    /// `relative` with its symlinks resolved inside the workspace, relative to its root
    /// (`.` for the root itself). A path that does not exist yet is allowed with
    /// `allow_new` when its parent does; the parent is resolved and the name appended.
    pub(super) fn locate(
        &self,
        dir: &Dir,
        relative: &str,
        allow_new: bool,
    ) -> Result<PathBuf, String> {
        let relative = &*self.within(relative)?;
        let path = clean(validate_relative(relative)?);
        let resolved = match self.canonical(dir, &path) {
            Ok(resolved) => resolved,
            // A new file in a folder reached through a link to elsewhere in the
            // workspace fails as a path leading outside, not as a missing one.
            Err(error)
                if allow_new
                    && (error.kind() == io::ErrorKind::NotFound
                        || std::fs::symlink_metadata(self.root.join(&path))
                            .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)) =>
            {
                let name = path
                    .file_name()
                    .ok_or(t!("无效的文件名", "Invalid file name"))?;
                let parent = path.parent().unwrap_or(Path::new(""));
                self.canonical(dir, parent)
                    .map_err(|error| {
                        denied(
                            &error,
                            t!(
                                "新文件的父目录必须已存在",
                                "The parent directory of a new file must already exist"
                            ),
                        )
                    })?
                    .join(name)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(self.missing(relative));
            }
            Err(error) => {
                return Err(denied(
                    &error,
                    t!(
                        "路径不存在或无法访问；新文件的父目录必须已存在",
                        "The path does not exist or cannot be accessed; the parent directory of a new file must already exist"
                    ),
                ));
            }
        };
        Ok(here(&resolved).to_path_buf())
    }

    /// What a model is told of a path that does not exist: where entries of its name are
    /// in the workspace, for one that guessed where a file is.
    pub(super) fn missing(&self, relative: &str) -> String {
        let found = self.namesakes(relative);
        if found.is_empty() {
            tf!(
                "{relative} 不存在；可以用 glob_files 或 list_directory 查找",
                "{relative} does not exist; glob_files or list_directory can find it"
            )
        } else {
            tf!(
                "{relative} 不存在。工作区里同名的有：{}",
                "{relative} does not exist. Entries of that name in the workspace: {}",
                found.join(", ")
            )
        }
    }

    /// Entries elsewhere in the workspace with the name a missing path ends in, nearest the
    /// root first and at most five. Only names are read, of at most 20,000 entries, past
    /// hidden folders, links and dependency and build folders.
    fn namesakes(&self, relative: &str) -> Vec<String> {
        let Some(name) = Path::new(relative).file_name() else {
            return Vec::new();
        };
        let name = name.to_string_lossy().to_lowercase();
        let (mut found, mut seen) = (Vec::new(), 0);
        let mut folders = std::collections::VecDeque::from([PathBuf::new()]);
        while let Some(folder) = folders.pop_front() {
            let Ok(entries) = std::fs::read_dir(self.root.join(&folder)) else {
                continue;
            };
            // No more of a huge folder than the entries left to look at are read.
            let mut entries: Vec<_> = entries.flatten().take(20_001 - seen).collect();
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                seen += 1;
                if seen > 20_000 || found.len() == 5 {
                    return found;
                }
                let entry_name = entry.file_name().to_string_lossy().into_owned();
                let path = folder.join(&entry_name);
                if entry_name.to_lowercase() == name {
                    found.push(path.to_string_lossy().replace('\\', "/"));
                }
                let skipped = entry_name.starts_with('.')
                    || matches!(
                        entry_name.as_str(),
                        "node_modules" | "target" | "__pycache__" | "venv"
                    );
                if !skipped && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    folders.push_back(path);
                }
            }
        }
        found
    }

    /// `path` with its links resolved, relative to the root. The directory handle refuses
    /// absolute link targets, even ones inside the workspace; for those the real path is
    /// looked up by name and kept only if it lies inside. Either way the result is a
    /// plain relative path that the caller uses through the handle, which stays confined
    /// whatever changes in between.
    fn canonical(&self, dir: &Dir, path: &Path) -> io::Result<PathBuf> {
        // A named pipe or device is itself, under its resolved folder: resolving a name
        // opens it, and a pipe opens only once something writes to it.
        let special = dir.symlink_metadata(here(path)).is_ok_and(|metadata| {
            let kind = metadata.file_type();
            !kind.is_dir() && !kind.is_file() && !kind.is_symlink()
        });
        if special && let Some(name) = path.file_name() {
            return match path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
            {
                Some(parent) => Ok(self.canonical(dir, parent)?.join(name)),
                None => Ok(PathBuf::from(name)),
            };
        }
        dir.canonicalize(here(path)).or_else(|error| {
            if !error.to_string().contains("outside of the filesystem") {
                return Err(error);
            }
            self.root
                .join(path)
                .canonicalize()
                .ok()
                .and_then(|real| real.strip_prefix(&self.root).ok().map(Path::to_path_buf))
                .ok_or(error)
        })
    }

    /// An entry itself, for operations that unlink or rename a symlink rather than its
    /// destination: the parent resolved inside the workspace, the last name kept as is.
    pub(super) fn locate_entry(
        &self,
        dir: &Dir,
        relative: &str,
        allow_new: bool,
    ) -> Result<PathBuf, String> {
        let path = clean(validate_relative(&self.within(relative)?)?);
        let name = path.file_name().ok_or(t!(
            "不能修改或删除工作区根目录",
            "Cannot modify or delete the workspace root directory"
        ))?;
        let parent = path.parent().unwrap_or(Path::new(""));
        let entry = self
            .locate(dir, &parent.to_string_lossy(), allow_new)?
            .join(name);
        if !allow_new && dir.symlink_metadata(&entry).is_err() {
            return Err(t!(
                "路径不存在或无法访问",
                "The path does not exist or cannot be accessed"
            )
            .into());
        }
        Ok(entry)
    }

    /// A directory path for `create_dir_all`, resolved like `locate` up to its deepest
    /// level that exists, with the missing names appended unchanged.
    pub(super) fn locate_tree(&self, dir: &Dir, relative: &str) -> Result<PathBuf, String> {
        let path = checked(&self.within(relative)?)?;
        let mut existing = path.as_path();
        let mut missing = Vec::new();
        while !existing.as_os_str().is_empty() && dir.symlink_metadata(existing).is_err() {
            missing.push(
                existing
                    .file_name()
                    .ok_or(t!("无效的目录路径", "Invalid directory path"))?,
            );
            existing = existing.parent().unwrap_or(Path::new(""));
        }
        let mut resolved = self.locate(dir, &existing.to_string_lossy(), false)?;
        resolved.extend(missing.into_iter().rev());
        Ok(here(&resolved).to_path_buf())
    }

    pub(super) fn resolve(&self, relative: &str, allow_new: bool) -> Result<PathBuf, String> {
        let relative = &*self.within(relative)?;
        let relative = validate_relative(relative)?;
        let path = self.root.join(relative);
        let resolved = match fs::symlink_metadata(&path) {
            Ok(_) => path.canonicalize(),
            Err(error) if allow_new && error.kind() == std::io::ErrorKind::NotFound => {
                let mut ancestor = path.as_path();
                let mut missing = Vec::new();
                while !ancestor.try_exists().unwrap_or(false) {
                    missing.push(ancestor.file_name().ok_or(t!("无效的文件名", "Invalid file name"))?.to_owned());
                    ancestor = ancestor.parent().ok_or(t!("无效的文件路径", "Invalid file path"))?;
                    if fs::symlink_metadata(ancestor).is_ok_and(|entry| is_link(&entry))
                        && !ancestor.exists()
                    {
                        return Err(t!("路径包含无法访问的符号链接", "The path contains a symbolic link that cannot be accessed").into());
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
        .map_err(|_| t!("路径不存在或无法访问；新文件的父目录必须已存在", "The path does not exist or cannot be accessed; the parent directory of a new file must already exist").to_string())?;
        if !resolved.starts_with(&self.root) {
            return Err(t!(
                "拒绝访问工作区以外的路径",
                "Access denied to paths outside the workspace"
            )
            .into());
        }
        Ok(resolved)
    }
}

/// A tool path checked for form (relative, no `..`) and without `.` parts, unresolved.
pub(super) fn checked(raw: &str) -> Result<PathBuf, String> {
    Ok(here(&clean(validate_relative(raw)?)).to_path_buf())
}

/// Refuses a resolved workspace path inside any `.git` directory, for every tool that
/// writes, moves or deletes. Git runs what `.git/config` and `.git/hooks` name outside the
/// sandbox the next time the user or their editor runs it, so the agent leaves git
/// metadata to git. Reads stay allowed.
pub(super) fn writable(path: &Path) -> Result<(), String> {
    if path
        .components()
        .any(|part| matches!(part, Component::Normal(name) if dot_git(name)))
    {
        return Err(t!(
            "不能用文件工具修改 .git 目录",
            "The file tools cannot modify the .git directory"
        )
        .into());
    }
    Ok(())
}

/// Whether a path part names `.git` as some file system reads it, as git itself checks:
/// in any case, with the characters macOS's HFS+ leaves out of names, with the dots and
/// spaces Windows drops from the end, with an NTFS stream after a colon, or by a Windows
/// short name such as `GIT~1`.
fn dot_git(name: &std::ffi::OsStr) -> bool {
    let ignored = |c: char| matches!(c, '\u{200c}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{206a}'..='\u{206f}' | '\u{feff}');
    let name: String = name
        .to_string_lossy()
        .chars()
        .filter(|c| !ignored(*c))
        .collect();
    let name = name
        .split(':')
        .next()
        .unwrap_or_default()
        .trim_end_matches(['.', ' '])
        .to_ascii_lowercase();
    name == ".git"
        || name
            .strip_prefix("git~")
            .is_some_and(|number| !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()))
}

/// A relative path without `.` parts; empty for the root.
fn clean(path: &Path) -> PathBuf {
    path.components()
        .filter(|c| !matches!(c, Component::CurDir))
        .collect()
}

/// The root as `.`, which every directory call accepts.
pub(super) fn here(path: &Path) -> &Path {
    if path.as_os_str().is_empty() {
        Path::new(".")
    } else {
        path
    }
}

/// The error for a failed workspace operation: a path that led outside the workspace
/// says so, anything else gets `fallback`.
pub(super) fn denied(error: &io::Error, fallback: &str) -> String {
    if error.to_string().contains("outside of the filesystem") {
        t!(
            "拒绝访问工作区以外的路径",
            "Access denied to paths outside the workspace"
        )
        .into()
    } else {
        fallback.into()
    }
}

/// Whether a workspace entry is a symlink (or, on Windows, another reparse point that
/// `file_type` reports as one).
pub(super) fn is_entry_link(metadata: &cap_std::fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

fn validate_relative(raw: &str) -> Result<&Path, String> {
    let path = Path::new(raw);
    for part in path.components() {
        match part {
            Component::Prefix(_) | Component::RootDir => {
                return Err(t!(
                    "工具路径必须相对于工作区",
                    "Tool paths must be relative to the workspace"
                )
                .into());
            }
            Component::ParentDir => {
                return Err(t!(
                    "拒绝访问工作区以外的路径（不允许 ..）",
                    "Access denied to paths outside the workspace (.. is not allowed)"
                )
                .into());
            }
            #[cfg(windows)]
            Component::Normal(name) if !valid_windows_name(&name.to_string_lossy()) => {
                return Err(t!(
                    "Windows 文件名包含保留名称或字符",
                    "The Windows file name contains a reserved name or character"
                )
                .into());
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
