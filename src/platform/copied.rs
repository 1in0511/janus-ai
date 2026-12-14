//! Files copied in a file manager (Finder, File Explorer, Files), as the clipboard holds
//! them: pasted, they go as attachments, as dropped ones do. The field would otherwise
//! get only their names on macOS and Linux, and nothing at all on Windows.

use std::path::PathBuf;

/// The files on the clipboard, none when it holds something else.
pub(crate) fn files() -> Vec<PathBuf> {
    #[cfg(test)]
    {
        COPIED.with(|copied| copied.borrow().clone())
    }
    #[cfg(not(test))]
    {
        arboard::Clipboard::new()
            .and_then(|mut clipboard| clipboard.get().file_list())
            .unwrap_or_default()
    }
}

#[cfg(test)]
thread_local! {
    /// What tests have put on the clipboard: they never touch the real one.
    static COPIED: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Puts `files` on this thread's clipboard, as a file manager copying them would.
#[cfg(test)]
pub(crate) fn copy(files: Vec<PathBuf>) {
    COPIED.with(|copied| *copied.borrow_mut() = files);
}
