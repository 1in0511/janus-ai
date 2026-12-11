//! Local data paths for the workspace agent.
use std::path::PathBuf;

pub fn home_directory() -> Option<PathBuf> {
    dirs::home_dir()
}

pub fn data_directory() -> PathBuf {
    if let Some(path) = std::env::var_os("JANUS_DATA_DIR").filter(|path| !path.is_empty()) {
        return PathBuf::from(path);
    }
    default_data_directory()
}

pub fn default_data_directory() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| home_directory().unwrap_or_else(std::env::temp_dir))
        .join(if cfg!(target_os = "linux") {
            "janus"
        } else {
            "Janus"
        })
}

/// Where Janus keeps what it can download or rebuild again: the user cache directory,
/// which backups skip and which may be cleared at any time, or the data directory when
/// `JANUS_DATA_DIR` is set.
pub fn cache_directory() -> PathBuf {
    if let Some(path) = std::env::var_os("JANUS_DATA_DIR").filter(|path| !path.is_empty()) {
        return PathBuf::from(path);
    }
    dirs::cache_dir()
        .map(|cache| {
            cache.join(if cfg!(target_os = "linux") {
                "janus"
            } else {
                "Janus"
            })
        })
        .unwrap_or_else(default_data_directory)
}

/// A directory name of its own for `workspace`: its name, for people looking, and a hash
/// of its full path. The hash is FNV-1a, which stays the same across releases.
pub fn workspace_key(workspace: &std::path::Path) -> String {
    let hash = workspace
        .as_os_str()
        .as_encoded_bytes()
        .iter()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
        });
    let name: String = workspace
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
        .take(32)
        .collect();
    format!("{name}-{hash:016x}")
}

/// A path without the `\\?\` prefix that canonicalizing adds on Windows, which other
/// programs such as Git do not accept.
pub fn plain(path: &std::path::Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    match text.strip_prefix(r"\\?\") {
        Some(rest) => PathBuf::from(rest),
        None => path.to_path_buf(),
    }
}
