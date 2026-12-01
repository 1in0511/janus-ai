//! Keep the same lock file across launches. Unlinking it could let two processes
//! lock different inodes. Closing the handle (including on process exit) releases it.
use std::{
    fs::{self, File, OpenOptions},
    io,
    path::Path,
};

pub(crate) fn acquire(directory: &Path) -> io::Result<Option<File>> {
    fs::create_dir_all(directory)?;
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    let path = directory.join("desktop.lock");
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION;
        match options.share_mode(0).open(path) {
            Err(error) if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) => Ok(None),
            result => result.map(Some),
        }
    }
    #[cfg(unix)]
    {
        use std::os::{fd::AsRawFd, unix::fs::OpenOptionsExt};
        let file = options.mode(0o600).open(path)?;
        loop {
            // SAFETY: the descriptor is owned by file throughout this call.
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                return Ok(Some(file));
            }
            let error = io::Error::last_os_error();
            match error.kind() {
                io::ErrorKind::Interrupted => continue,
                io::ErrorKind::WouldBlock => return Ok(None),
                _ => return Err(error),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn excludes_second_launch_until_first_handle_is_closed() {
        let directory = tempfile::tempdir().unwrap();
        let first = acquire(directory.path()).unwrap().unwrap();
        assert!(acquire(directory.path()).unwrap().is_none());
        drop(first);
        assert!(acquire(directory.path()).unwrap().is_some());
    }

    #[test]
    fn separate_data_directories_lock_independently() {
        // main locks the active data directory, so a dev build on its own
        // JANUS_DATA_DIR runs beside the installed app instead of being refused.
        let installed = tempfile::tempdir().unwrap();
        let dev = tempfile::tempdir().unwrap();
        let _installed = acquire(installed.path()).unwrap().unwrap();
        let _dev = acquire(dev.path()).unwrap().unwrap();
        assert!(dev.path().join("desktop.lock").exists());
    }
}
