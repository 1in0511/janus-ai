//! Free room on a disk, so that a copy Janus makes for you never takes the room its
//! saves need.
use std::path::Path;

/// Bytes this user may still write on the disk that holds `path`, an existing folder,
/// where the system says.
#[cfg(unix)]
#[allow(clippy::unnecessary_cast)] // The field types differ between systems.
pub(crate) fn available(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `path` ends in a NUL, and `stats` is read only after the call filled it.
    let stats = unsafe {
        if libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) != 0 {
            return None;
        }
        stats.assume_init()
    };
    Some((stats.f_bavail as u64).saturating_mul(stats.f_frsize as u64))
}

#[cfg(windows)]
pub(crate) fn available(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free = 0u64;
    // SAFETY: `wide` ends in a NUL, and the call writes only `free`.
    let done = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (done != 0).then_some(free)
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn available(_: &Path) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_room_left_on_a_disk_is_known() {
        let room = super::available(&std::env::temp_dir()).unwrap();
        assert!(room > 0);
        assert!(super::available(std::path::Path::new("/no/such/folder/anywhere")).is_none());
    }
}
