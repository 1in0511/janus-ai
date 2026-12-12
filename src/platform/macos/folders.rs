use objc2_app_kit::{NSModalResponseOK, NSOpenPanel, NSSavePanel};
use objc2_foundation::{MainThreadMarker, NSString, NSURL};
use std::path::{Path, PathBuf};

pub fn choose_directory(current: Option<&Path>) -> Result<Option<PathBuf>, String> {
    let title = NSString::from_str(t!("选择工作区", "Choose workspace"));
    choose_named_directory(current, &title, &title)
}

fn choose_named_directory(
    current: Option<&Path>,
    title: &NSString,
    prompt: &NSString,
) -> Result<Option<PathBuf>, String> {
    let main = MainThreadMarker::new().ok_or(t!(
        "目录选择需要在主线程运行",
        "The folder picker must run on the main thread"
    ))?;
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
            .ok_or(t!("无法读取所选目录", "Could not read the chosen folder"))?;
        Ok(Some(PathBuf::from(path.to_string())))
    }
}

pub fn choose_export() -> Result<Option<PathBuf>, String> {
    choose_save(
        t!("导出对话", "Export chats"),
        "Janus-conversations.json",
        ("JSON", "json"),
    )
}

pub fn choose_save(
    title: &str,
    file_name: &str,
    _filter: (&str, &str),
) -> Result<Option<PathBuf>, String> {
    let main = MainThreadMarker::new().ok_or(t!(
        "文件选择需要在主线程运行",
        "The file picker must run on the main thread"
    ))?;
    // SAFETY: The save panel and returned URL are used only on the main thread.
    unsafe {
        let panel = NSSavePanel::savePanel(main);
        panel.setTitle(Some(&*NSString::from_str(title)));
        panel.setNameFieldStringValue(&NSString::from_str(file_name));
        panel.setCanCreateDirectories(true);
        if panel.runModal() != NSModalResponseOK {
            return Ok(None);
        }
        let path = panel
            .URL()
            .and_then(|url| url.path())
            .ok_or(t!("无法读取导出路径", "Could not read the export path"))?;
        Ok(Some(PathBuf::from(path.to_string())))
    }
}

pub fn choose_import() -> Result<Option<PathBuf>, String> {
    choose_open(t!("导入对话", "Import chats"), ("JSON", &["json", "zip"]))
}

pub fn choose_open(title: &str, _filter: (&str, &[&str])) -> Result<Option<PathBuf>, String> {
    let main = MainThreadMarker::new().ok_or(t!(
        "文件选择需要在主线程运行",
        "The file picker must run on the main thread"
    ))?;
    // SAFETY: The open panel and returned URL are used only on the main thread.
    unsafe {
        let panel = NSOpenPanel::openPanel(main);
        panel.setCanChooseFiles(true);
        panel.setCanChooseDirectories(false);
        panel.setAllowsMultipleSelection(false);
        panel.setTitle(Some(&*NSString::from_str(title)));
        if panel.runModal() != NSModalResponseOK {
            return Ok(None);
        }
        let path = panel
            .URL()
            .and_then(|url| url.path())
            .ok_or(t!("无法读取导入路径", "Could not read the import path"))?;
        Ok(Some(PathBuf::from(path.to_string())))
    }
}

pub fn choose_attachments() -> Result<Vec<PathBuf>, String> {
    let main = MainThreadMarker::new().ok_or(t!(
        "文件选择需要在主线程运行",
        "The file picker must run on the main thread"
    ))?;
    // SAFETY: Panel and URLs stay on the main thread; only owned paths escape.
    unsafe {
        let panel = NSOpenPanel::openPanel(main);
        panel.setCanChooseFiles(true);
        panel.setCanChooseDirectories(false);
        panel.setAllowsMultipleSelection(true);
        panel.setTitle(Some(&*NSString::from_str(t!(
            "添加图片或文件",
            "Add images or files"
        ))));
        panel.setPrompt(Some(&*NSString::from_str(t!("添加", "Add"))));
        if panel.runModal() != NSModalResponseOK {
            return Ok(Vec::new());
        }
        panel
            .URLs()
            .iter()
            .map(|url| {
                url.path()
                    .map(|path| PathBuf::from(path.to_string()))
                    .ok_or_else(|| {
                        t!("无法读取附件路径", "Could not read the attachment path").into()
                    })
            })
            .collect()
    }
}

/// A message the user has to see before anything else happens, as why Janus could not
/// start; nothing is done when this is not the main thread.
pub fn alert(title: &str, message: &str) {
    use objc2::{class, msg_send, msg_send_id, rc::Retained, runtime::AnyObject};
    if MainThreadMarker::new().is_none() {
        return;
    }
    // SAFETY: NSApplication and NSAlert are used through their public selectors, on the
    // main thread; the alert is retained until it is closed.
    unsafe {
        let application: Retained<AnyObject> =
            msg_send_id![class!(NSApplication), sharedApplication];
        let _: () = msg_send![&*application, activateIgnoringOtherApps: true];
        let alert: Retained<AnyObject> = msg_send_id![class!(NSAlert), new];
        let _: () = msg_send![&*alert, setMessageText: &*NSString::from_str(title)];
        let _: () = msg_send![&*alert, setInformativeText: &*NSString::from_str(message)];
        let _: isize = msg_send![&*alert, runModal];
    }
}
