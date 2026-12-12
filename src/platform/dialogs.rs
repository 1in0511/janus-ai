#[cfg(target_os = "macos")]
pub use super::macos::{
    alert, choose_attachments, choose_directory, choose_export, choose_import, choose_open,
    choose_save,
};

#[cfg(any(target_os = "linux", target_os = "windows"))]
mod desktop {
    use rfd::FileDialog;
    use std::path::{Path, PathBuf};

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
        let mut dialog = FileDialog::new().set_title(t!("选择工作区", "Choose workspace"));
        if let Some(current) = current {
            dialog = dialog.set_directory(current);
        }
        Ok(dialog.pick_folder())
    }

    pub(crate) fn choose_attachments() -> Result<Vec<PathBuf>, String> {
        Ok(FileDialog::new()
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
        Ok(FileDialog::new()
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
        Ok(FileDialog::new()
            .set_title(title)
            .add_filter(kind, extensions)
            .pick_file())
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) use desktop::*;
