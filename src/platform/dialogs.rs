#[cfg(target_os = "macos")]
pub use super::macos::{
    choose_attachments, choose_directory, choose_export, choose_import, choose_save,
};

#[cfg(any(target_os = "linux", target_os = "windows"))]
mod desktop {
    use rfd::FileDialog;
    use std::path::{Path, PathBuf};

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
        Ok(FileDialog::new()
            .set_title(t!("导入对话", "Import chats"))
            .add_filter(t!("对话文件", "Chat files"), &["json", "zip"])
            .pick_file())
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) use desktop::*;
