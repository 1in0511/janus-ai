#[cfg(target_os = "macos")]
pub use super::macos::{
    alert, choose_attachments, choose_directory, choose_export, choose_import, choose_open,
    choose_save,
};

#[cfg(any(target_os = "linux", target_os = "windows"))]
mod desktop {
    use raw_window_handle::{
        DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawDisplayHandle,
        RawWindowHandle, WindowHandle,
    };
    use rfd::FileDialog;
    use std::{
        cell::Cell,
        path::{Path, PathBuf},
    };

    thread_local! {
        /// Janus's window, which file dialogs open over: one with no parent can go
        /// behind the window on Windows, which then waits on a dialog out of sight.
        static WINDOW: Cell<Option<(RawWindowHandle, RawDisplayHandle)>> =
            const { Cell::new(None) };
    }

    struct Window(RawWindowHandle, RawDisplayHandle);

    impl HasWindowHandle for Window {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            // SAFETY: the handle is Janus's window, which lives as long as the app does,
            // and dialogs open only from its thread while it runs.
            Ok(unsafe { WindowHandle::borrow_raw(self.0) })
        }
    }

    impl HasDisplayHandle for Window {
        fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
            // SAFETY: as for the window handle.
            Ok(unsafe { DisplayHandle::borrow_raw(self.1) })
        }
    }

    /// Makes Janus's window the parent of the file dialogs that open after.
    pub(crate) fn open_over(cc: &eframe::CreationContext<'_>) {
        if let (Ok(window), Ok(display)) = (cc.window_handle(), cc.display_handle()) {
            WINDOW.with(|cell| cell.set(Some((window.as_raw(), display.as_raw()))));
        }
    }

    fn dialog() -> FileDialog {
        match WINDOW.with(Cell::get) {
            Some((window, display)) => FileDialog::new().set_parent(&Window(window, display)),
            None => FileDialog::new(),
        }
    }

    /// A message the user has to see before anything else happens, as why Janus could
    /// not start.
    pub(crate) fn alert(title: &str, message: &str) {
        let _ = rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title(title)
            .set_description(message)
            .set_buttons(rfd::MessageButtons::Ok)
            .show();
    }

    pub(crate) fn choose_directory(current: Option<&Path>) -> Result<Option<PathBuf>, String> {
        let mut dialog = dialog().set_title(t!("选择工作区", "Choose workspace"));
        if let Some(current) = current {
            dialog = dialog.set_directory(current);
        }
        Ok(dialog.pick_folder())
    }

    pub(crate) fn choose_attachments() -> Result<Vec<PathBuf>, String> {
        Ok(dialog()
            .set_title(t!("添加图片或文件", "Add images or files"))
            .pick_files()
            .unwrap_or_default())
    }

    pub(crate) fn choose_export() -> Result<Option<PathBuf>, String> {
        choose_save(
            t!("导出对话", "Export chats"),
            "Janus-conversations.json",
            ("JSON", "json"),
        )
    }

    pub(crate) fn choose_save(
        title: &str,
        file_name: &str,
        (kind, extension): (&str, &str),
    ) -> Result<Option<PathBuf>, String> {
        Ok(dialog()
            .set_title(title)
            .set_file_name(file_name)
            .add_filter(kind, &[extension])
            .save_file())
    }

    pub(crate) fn choose_import() -> Result<Option<PathBuf>, String> {
        choose_open(
            t!("导入对话", "Import chats"),
            (t!("对话文件", "Chat files"), &["json", "zip"]),
        )
    }

    pub(crate) fn choose_open(
        title: &str,
        (kind, extensions): (&str, &[&str]),
    ) -> Result<Option<PathBuf>, String> {
        Ok(dialog()
            .set_title(title)
            .add_filter(kind, extensions)
            .pick_file())
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) use desktop::*;
