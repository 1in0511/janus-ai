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
