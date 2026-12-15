//! Settings saved to a file, to set up Janus the same way on another computer: model
//! services with their keys, MCP servers, saved prompts and preferences.

use crate::domain::Settings;
use serde_json::{Value, json};
use std::{collections::HashSet, io::Read, path::Path};

const FORMAT: &str = "janus-settings";
const VERSION: u64 = 1;
const MAX_BYTES: u64 = 8 * 1024 * 1024;

pub(crate) fn export(path: &Path, settings: &Settings) -> Result<(), String> {
    let data = serde_json::to_vec_pretty(&json!({
        "format": FORMAT,
        "version": VERSION,
        "settings": settings,
    }))
    .map_err(|_| t!("无法序列化设置", "Could not serialize the settings"))?;
    super::archive::write_private(path, &data)
}

pub(crate) fn import(path: &Path) -> Result<Settings, String> {
    let not_settings = || -> String {
        t!(
            "这不是 Janus 导出的设置文件",
            "This is not a settings file exported by Janus"
        )
        .into()
    };
    // A named pipe picked by mistake is read as empty rather than waited on.
    let file = crate::workspace::open_any_to_read(path)
        .map_err(|_| t!("无法打开设置文件", "Could not open the settings file"))?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| t!("无法读取设置文件", "Could not read the settings file"))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(not_settings());
    }
    // Saved again by an editor or PowerShell 5, the file may start with a byte order mark.
    let text = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    let mut value: Value = serde_json::from_slice(text).map_err(|_| not_settings())?;
    if value["format"] != FORMAT {
        return Err(not_settings());
    }
    let version = value["version"].as_u64().ok_or_else(not_settings)?;
    if version > VERSION {
        return Err(tf!(
            "设置文件来自更新版本的 Janus（格式 {version}），请先升级",
            "The settings file comes from a newer Janus (format {version}); update Janus first"
        ));
    }
    // A newer Janus may name a service type or choice this one does not know, in a file
    // of the same format.
    let mut settings: Settings =
        serde_json::from_value(value["settings"].take()).map_err(|error| {
            if error.to_string().starts_with("unknown variant") {
                tf!(
                    "设置文件来自更新版本的 Janus，这个版本读不了（{error}），请先升级",
                    "The settings file comes from a newer Janus, which this one cannot read ({error}); update Janus first"
                )
            } else {
                tf!(
                    "Janus 设置文件已损坏：{error}",
                    "The Janus settings file is damaged: {error}"
                )
            }
        })?;
    // A file edited by hand may give two services one id; each keeps its own.
    let mut seen = HashSet::new();
    let mut next = settings
        .services()
        .map(|service| service.id)
        .max()
        .unwrap_or(0);
    for service in std::iter::once(&mut settings.connection).chain(&mut settings.other_services) {
        if !seen.insert(service.id) {
            next = next.saturating_add(1);
            service.id = next;
            seen.insert(next);
        }
    }
    settings.normalize();
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::settings::ModelService;

    fn folder() -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(format!(
            "janus-settings-file-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn settings_come_back_as_they_were_exported() {
        let folder = folder();
        let path = folder.join("Janus-settings.json");
        let settings = Settings {
            connection: ModelService {
                id: 3,
                name: "Gateway".into(),
                base_url: "https://gateway.example.com/v1".into(),
                api_key: "gateway-key".into(),
                headers: r#"{"X-Title":"Janus"}"#.into(),
                custom_models: "my-deployment".into(),
                ..Default::default()
            },
            other_services: vec![ModelService {
                id: 4,
                name: "Local".into(),
                ..Default::default()
            }],
            instructions: "Answer briefly.".into(),
            ..Default::default()
        };
        export(&path, &settings).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(import(&path).unwrap() == settings);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn other_files_and_newer_formats_are_refused() {
        let folder = folder();
        let path = folder.join("other.json");
        for (text, expected) in [
            ("not json", "这不是 Janus 导出的设置文件"),
            (r#"{"chats":[]}"#, "这不是 Janus 导出的设置文件"),
            (
                r#"{"format":"janus-settings","version":2,"settings":{}}"#,
                "更新版本",
            ),
            (
                r#"{"format":"janus-settings","version":1,"settings":{"provider":"future-cloud"}}"#,
                "更新版本",
            ),
            (
                r#"{"format":"janus-settings","version":1,"settings":{"other_services":7}}"#,
                "设置文件已损坏",
            ),
        ] {
            std::fs::write(&path, text).unwrap();
            let error = import(&path).err().unwrap();
            assert!(error.contains(expected), "{text}: {error}");
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_file_saved_again_with_a_byte_order_mark_is_read() {
        let folder = folder();
        let path = folder.join("Janus-settings.json");
        let settings = Settings {
            instructions: "Answer briefly.".into(),
            ..Default::default()
        };
        export(&path, &settings).unwrap();
        let mut bytes = b"\xEF\xBB\xBF".to_vec();
        bytes.extend(std::fs::read(&path).unwrap());
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(import(&path).unwrap().instructions, "Answer briefly.");
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// Picked in a file dialog by mistake, a named pipe is refused without
    /// waiting for something to write to it.
    #[cfg(unix)]
    #[test]
    fn a_named_pipe_picked_to_import_is_not_waited_on() {
        let folder = folder();
        let pipe = folder.join("pipe");
        let name = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let (send, answer) = std::sync::mpsc::channel();
        let database = folder.join("state.sqlite3");
        std::thread::spawn(move || {
            let settings = import(&pipe).err();
            let chats = crate::storage::archive::import_into(&pipe, &database).err();
            let _ = send.send((settings, chats));
        });
        let (settings, chats) = answer
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("refused at once");
        assert!(settings.is_some() && chats.is_some());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn services_that_share_an_id_each_get_their_own() {
        let folder = folder();
        let path = folder.join("edited.json");
        std::fs::write(
            &path,
            r#"{"format":"janus-settings","version":1,"settings":{"id":2,"name":"A","other_services":[{"id":2,"name":"B"},{"id":2,"name":"C"}]}}"#,
        )
        .unwrap();
        let settings = import(&path).unwrap();
        let ids: Vec<u64> = settings.services().map(|service| service.id).collect();
        assert_eq!(ids, [2, 3, 4]);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
