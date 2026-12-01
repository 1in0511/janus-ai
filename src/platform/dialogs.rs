#[cfg(target_os = "macos")]
pub use super::macos::{choose_attachments, choose_directory, choose_export, choose_import};

#[cfg(any(target_os = "linux", target_os = "windows"))]
mod desktop {
    use rfd::FileDialog;
    use std::path::{Path, PathBuf};

    pub(crate) fn choose_directory(current: Option<&Path>) -> Result<Option<PathBuf>, String> {
        let mut dialog = FileDialog::new().set_title("选择工作区");
        if let Some(current) = current {
            dialog = dialog.set_directory(current);
        }
        Ok(dialog.pick_folder())
    }

    pub(crate) fn choose_attachments() -> Result<Vec<PathBuf>, String> {
        Ok(FileDialog::new()
            .set_title("添加图片或文件")
            .pick_files()
            .unwrap_or_default())
    }

    pub(crate) fn choose_export() -> Result<Option<PathBuf>, String> {
        Ok(FileDialog::new()
            .set_title("导出对话")
            .set_file_name("Janus-conversations.json")
            .add_filter("JSON", &["json"])
            .save_file())
    }

    pub(crate) fn choose_import() -> Result<Option<PathBuf>, String> {
        Ok(FileDialog::new()
            .set_title("导入对话")
            .add_filter("JSON", &["json"])
            .pick_file())
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) use desktop::*;
