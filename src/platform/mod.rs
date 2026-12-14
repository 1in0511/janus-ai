pub(crate) mod command_line;
pub(crate) mod copied;
pub(crate) mod disk;
pub(crate) mod editors;
pub(crate) mod encoding;
pub(crate) mod login;
#[cfg(target_os = "macos")]
pub mod macos;
pub(crate) mod open_folder;
pub(crate) mod single_instance;

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) mod desktop;
pub(crate) mod dialogs;
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
pub(crate) mod preview_policy;
#[cfg(target_os = "linux")]
pub(crate) mod shortcut;

#[cfg(target_os = "windows")]
pub(crate) mod windows;
