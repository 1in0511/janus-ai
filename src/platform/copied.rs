//! The clipboard beyond the plain text egui handles. Files copied in a file manager
//! (Finder, File Explorer, Files): pasted, they go as attachments, as dropped ones do;
//! the field would otherwise get only their names on macOS and Linux, and nothing at all
//! on Windows. And a reply copied as HTML beside its Markdown, so it pastes formatted.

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

thread_local! {
    /// The clipboard rich copies go through, kept for as long as the window runs: on
    /// Linux what was copied lasts only while the handle that copied it does.
    #[cfg(not(test))]
    static CLIPBOARD: std::cell::RefCell<Option<arboard::Clipboard>> =
        const { std::cell::RefCell::new(None) };
    /// What tests have copied as HTML and its text.
    #[cfg(test)]
    static RICH: std::cell::RefCell<Option<(String, String)>> =
        const { std::cell::RefCell::new(None) };
}

/// Puts `html` on the clipboard with `text` beside it for places that take plain text,
/// telling whether it could; when not, the caller copies the text alone.
pub(crate) fn put_rich(html: &str, text: &str) -> bool {
    #[cfg(test)]
    {
        RICH.with(|rich| *rich.borrow_mut() = Some((html.to_owned(), text.to_owned())));
        true
    }
    #[cfg(not(test))]
    {
        CLIPBOARD.with(|clipboard| {
            let mut clipboard = clipboard.borrow_mut();
            if clipboard.is_none() {
                *clipboard = arboard::Clipboard::new().ok();
            }
            // macOS wraps the HTML in a page that says it is UTF-8, and Windows' format
            // is UTF-8 by definition; elsewhere it goes as it is, so it says so itself,
            // or Chinese may be read as another encoding.
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            let html = format!("<meta charset=\"utf-8\">{html}");
            clipboard
                .as_mut()
                .is_some_and(|clipboard| clipboard.set().html(&*html, Some(text)).is_ok())
        })
    }
}

/// The HTML and text last copied on this thread, taken.
#[cfg(test)]
pub(crate) fn take_rich() -> Option<(String, String)> {
    RICH.with(|rich| rich.borrow_mut().take())
}
