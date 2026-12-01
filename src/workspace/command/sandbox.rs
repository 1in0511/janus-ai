use std::{collections::BTreeMap, ffi::OsString};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub(super) use linux::Runtime;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(super) use macos::Runtime;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub(super) use windows::Job;
#[cfg(target_os = "windows")]
pub(super) use windows::Runtime;

pub(super) type Environment = BTreeMap<OsString, OsString>;

#[cfg(not(target_os = "macos"))]
const BUBBLEWRAP_OPTIONS: &str = "--unshare-user --unshare-pid --unshare-ipc --unshare-uts --disable-userns --die-with-parent --new-session --cap-drop ALL --clearenv --proc /proc --dev /dev --tmpfs /tmp";
