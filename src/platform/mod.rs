#[cfg(target_os = "macos")]
pub mod macos;
pub(crate) mod single_instance;

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) mod desktop;
pub(crate) mod dialogs;
#[cfg(target_os = "linux")]
pub(crate) mod shortcut;

#[cfg(target_os = "windows")]
pub(crate) mod windows;
