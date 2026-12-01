use objc2_app_kit::{NSModalResponseOK, NSOpenPanel, NSSavePanel};
use objc2_foundation::{MainThreadMarker, NSString, NSURL, ns_string};
use std::path::{Path, PathBuf};

pub fn choose_directory(current: Option<&Path>) -> Result<Option<PathBuf>, String> {
    choose_named_directory(current, ns_string!("选择工作区"), ns_string!("选择工作区"))
}

fn choose_named_directory(
    current: Option<&Path>,
    title: &NSString,
    prompt: &NSString,
) -> Result<Option<PathBuf>, String> {
    let main = MainThreadMarker::new().ok_or("目录选择需要在主线程运行")?;
    // SAFETY: The panel and its URLs are retained locally and used only on the main thread.
    // The only value crossing this bridge is an owned filesystem path.
    unsafe {
        let panel = NSOpenPanel::openPanel(main);
        panel.setCanChooseFiles(false);
        panel.setCanChooseDirectories(true);
        panel.setAllowsMultipleSelection(false);
        panel.setTitle(Some(title));
        panel.setPrompt(Some(prompt));
        if let Some(path) = current {
            let path = NSString::from_str(&path.to_string_lossy());
            let url = NSURL::fileURLWithPath_isDirectory(&path, true);
            panel.setDirectoryURL(Some(&url));
        }
        if panel.runModal() != NSModalResponseOK {
            return Ok(None);
        }
        let path = panel
            .URL()
            .and_then(|url| url.path())
            .ok_or("无法读取所选目录")?;
        Ok(Some(PathBuf::from(path.to_string())))
    }
}

pub fn choose_export() -> Result<Option<PathBuf>, String> {
    let main = MainThreadMarker::new().ok_or("文件选择需要在主线程运行")?;
    // SAFETY: The save panel and returned URL are used only on the main thread.
    unsafe {
        let panel = NSSavePanel::savePanel(main);
        panel.setTitle(Some(ns_string!("导出对话")));
        panel.setNameFieldStringValue(ns_string!("Janus-conversations.json"));
        panel.setCanCreateDirectories(true);
        if panel.runModal() != NSModalResponseOK {
            return Ok(None);
        }
        let path = panel
            .URL()
            .and_then(|url| url.path())
            .ok_or("无法读取导出路径")?;
        Ok(Some(PathBuf::from(path.to_string())))
    }
}

pub fn choose_import() -> Result<Option<PathBuf>, String> {
    let main = MainThreadMarker::new().ok_or("文件选择需要在主线程运行")?;
    // SAFETY: The open panel and returned URL are used only on the main thread.
    unsafe {
        let panel = NSOpenPanel::openPanel(main);
        panel.setCanChooseFiles(true);
        panel.setCanChooseDirectories(false);
        panel.setAllowsMultipleSelection(false);
        panel.setTitle(Some(ns_string!("导入对话")));
        if panel.runModal() != NSModalResponseOK {
            return Ok(None);
        }
        let path = panel
            .URL()
            .and_then(|url| url.path())
            .ok_or("无法读取导入路径")?;
        Ok(Some(PathBuf::from(path.to_string())))
    }
}

pub fn choose_attachments() -> Result<Vec<PathBuf>, String> {
    let main = MainThreadMarker::new().ok_or("文件选择需要在主线程运行")?;
    // SAFETY: Panel and URLs stay on the main thread; only owned paths escape.
    unsafe {
        let panel = NSOpenPanel::openPanel(main);
        panel.setCanChooseFiles(true);
        panel.setCanChooseDirectories(false);
        panel.setAllowsMultipleSelection(true);
        panel.setTitle(Some(ns_string!("添加图片或文件")));
        panel.setPrompt(Some(ns_string!("添加")));
        if panel.runModal() != NSModalResponseOK {
            return Ok(Vec::new());
        }
        panel
            .URLs()
            .iter()
            .map(|url| {
                url.path()
                    .map(|path| PathBuf::from(path.to_string()))
                    .ok_or_else(|| "无法读取附件路径".into())
            })
            .collect()
    }
}
