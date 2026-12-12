use crate::domain::Chat;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::{
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

mod foreign;
mod zip_file;

const VERSION: u32 = 2;
const MAX_BYTES: u64 = 256 * 1024 * 1024;
/// The attachments an export holds, at most, before base64; those past it are left out,
/// so the chats are still backed up.
const MAX_ASSET_BYTES: usize = 160 * 1024 * 1024;
/// ChatGPT and Claude exports.
const MAX_FOREIGN_BYTES: u64 = 256 * 1024 * 1024;

pub(crate) struct ImportedChats(pub Vec<Chat>);
impl std::fmt::Debug for ImportedChats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("ImportedChats").field(&self.0.len()).finish()
    }
}

#[derive(Serialize, Deserialize)]
struct Archive {
    version: u32,
    chats: Vec<Chat>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    assets: BTreeMap<String, String>,
}

/// Writes the chats and their attachments to `path`, and returns how many attachments
/// were left out: those that could no longer be read, and those past `MAX_ASSET_BYTES`
/// or the room the chats leave in `MAX_BYTES`.
/// They come back from the backup as attachments that are no longer available.
pub(crate) fn export(path: &Path, mut chats: Vec<Chat>) -> Result<usize, String> {
    let mut assets = BTreeMap::new();
    let mut left_out = std::collections::BTreeSet::new();
    let mut asset_bytes = 0;
    // The attachments take only the room the chats leave: many long chats with many
    // pictures still export, with the pictures past it left out.
    let chat_bytes = serde_json::to_vec(&chats)
        .map_err(|_| t!("无法序列化对话", "Could not serialize the chats"))?
        .len();
    let room = (MAX_BYTES as usize).saturating_sub(chat_bytes + 1024);
    // Each asset as written: its base64 text, its id and the quotes around both.
    let written = |id: &str, bytes: usize| bytes.div_ceil(3) * 4 + id.len() + 8;
    let mut written_bytes = 0;
    for attachment in all_attachments(&mut chats) {
        if assets.contains_key(&attachment.id) || left_out.contains(&attachment.id) {
            continue;
        }
        let mut file = attachment.clone();
        let size = attachment.byte_len as usize;
        let fits = asset_bytes + size <= MAX_ASSET_BYTES
            && written_bytes + written(&attachment.id, size) <= room;
        match fits.then(|| crate::storage::attachments::hydrate(&mut file)) {
            Some(Ok(()))
                if written_bytes
                    + written(
                        &attachment.id,
                        file.data.as_deref().unwrap_or_default().len(),
                    )
                    <= room =>
            {
                let bytes = file.data.as_deref().unwrap_or_default();
                asset_bytes += bytes.len();
                written_bytes += written(&attachment.id, bytes.len());
                assets.insert(attachment.id.clone(), STANDARD.encode(bytes));
            }
            _ => {
                left_out.insert(attachment.id.clone());
            }
        }
    }
    let data = serde_json::to_vec(&Archive {
        version: VERSION,
        chats,
        assets,
    })
    .map_err(|_| t!("无法序列化对话", "Could not serialize the chats"))?;
    if data.len() as u64 > MAX_BYTES {
        return Err(tf!(
            "导出内容超过 {} MiB",
            "The export exceeds {} MiB",
            MAX_BYTES >> 20
        ));
    }
    write_private(path, &data)?;
    Ok(left_out.len())
}

/// Writes `data` to `path`, readable only by the user, staged beside it so an existing
/// file is kept if writing fails.
pub(crate) fn write_private(path: &Path, data: &[u8]) -> Result<(), String> {
    let temporary = path.with_file_name(format!(
        ".janus-export-{}-{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temporary)
        .map_err(|_| t!("无法写入导出位置", "Could not write to the export location"))?;
    let result = (|| {
        file.write_all(data)
            .map_err(|_| t!("导出写入失败", "Could not write the export"))?;
        file.sync_all()
            .map_err(|_| t!("导出同步失败", "Could not sync the export"))?;
        drop(file);
        fs::rename(&temporary, path)
            .map_err(|_| t!("无法保存导出文件", "Could not save the export file"))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

pub(crate) fn import_into(path: &Path, database: &Path) -> Result<Vec<Chat>, String> {
    let mut file =
        fs::File::open(path).map_err(|_| t!("无法打开对话文件", "Could not open the chat file"))?;
    let mut start = [0; 4];
    let zipped = file.read_exact(&mut start).is_ok() && start == *b"PK\x03\x04";
    // An export's ZIP file holds every picture of the account; only its
    // conversations.json is read.
    let bytes = if zipped {
        foreign::conversations_in_zip(&mut file, MAX_FOREIGN_BYTES)?
    } else {
        let mut bytes = Vec::new();
        file.seek(SeekFrom::Start(0))
            .and_then(|_| {
                Read::by_ref(&mut file)
                    .take(MAX_FOREIGN_BYTES + 1)
                    .read_to_end(&mut bytes)
            })
            .map_err(|_| t!("无法读取对话文件", "Could not read the chat file"))?;
        if bytes.len() as u64 > MAX_FOREIGN_BYTES {
            return Err(t!(
                "对话文件不能超过 256 MiB",
                "The chat file can't exceed 256 MiB"
            )
            .into());
        }
        bytes
    };
    let repository = crate::storage::attachments::Repository::new(database);
    let parsed = (bytes.len() as u64 <= MAX_BYTES)
        .then(|| serde_json::from_slice::<Archive>(&bytes).ok())
        .flatten();
    let mut archive = match parsed {
        Some(archive) => archive,
        None => {
            let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| {
                t!(
                    "不是有效的 Janus 对话文件，也不是 ChatGPT 或 Claude 的导出",
                    "Not a valid Janus chat file, nor a ChatGPT or Claude export"
                )
            })?;
            drop(bytes);
            let chats = foreign::chats(&value, &repository).ok_or(t!(
                "不是有效的 Janus 对话文件，也不是 ChatGPT 或 Claude 的导出",
                "Not a valid Janus chat file, nor a ChatGPT or Claude export"
            ))??;
            if chats.len() > 10_000 {
                return Err(t!(
                    "一次最多导入 10000 个对话",
                    "You can import up to 10000 chats at once"
                )
                .into());
            }
            return Ok(chats);
        }
    };
    if archive.version != VERSION {
        return Err(t!(
            "暂不支持此版本的对话文件",
            "This version of the chat file isn't supported"
        )
        .into());
    }
    if archive.chats.len() > 10_000 {
        return Err(t!(
            "一次最多导入 10000 个对话",
            "You can import up to 10000 chats at once"
        )
        .into());
    }
    let mut imported = BTreeMap::new();
    for chat in &archive.chats {
        crate::storage::attachments::check_count(&[], &chat.draft_attachments)?;
        for message in &chat.messages {
            crate::storage::attachments::check_count(&[], &message.attachments)?;
        }
    }
    for attachment in all_attachments(&mut archive.chats) {
        if let Some(owned) = imported.get(&attachment.id) {
            *attachment = crate::domain::attachment::Attachment::clone(owned);
            continue;
        }
        // Left out of the backup: kept in its message, as no longer available.
        let Some(encoded) = archive.assets.get(&attachment.id) else {
            attachment.path = None;
            attachment.data = None;
            continue;
        };
        let bytes = STANDARD.decode(encoded).map_err(|_| {
            t!(
                "备份附件编码无效",
                "The backup attachment encoding is invalid"
            )
        })?;
        // Kept as an attachment added now would be: a picture saved by an older Janus
        // larger than a service takes comes back smaller, with its new size and type.
        let owned = repository.add_bytes(&attachment.name, &bytes)?;
        imported.insert(attachment.id.clone(), owned.clone());
        *attachment = owned;
    }
    Ok(archive.chats)
}

fn all_attachments(
    chats: &mut [Chat],
) -> impl Iterator<Item = &mut crate::domain::attachment::Attachment> {
    chats.iter_mut().flat_map(|chat| {
        chat.draft_attachments.iter_mut().chain(
            chat.messages
                .iter_mut()
                .flat_map(|m| m.attachments.iter_mut()),
        )
    })
}

#[cfg(test)]
fn import(path: &Path) -> Result<Vec<Chat>, String> {
    import_into(path, &crate::storage::Store::default_path())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chatgpt_exports_import_from_their_zip_file() {
        let directory = std::env::temp_dir().join(format!(
            "janus-foreign-zip-{}",
            crate::domain::execution::timestamp()
        ));
        fs::create_dir(&directory).unwrap();
        let conversations = serde_json::json!([{
            "title": "Hello", "update_time": 1_700_000_000.0, "current_node": "b",
            "mapping": {
                "a": {"message": {"author": {"role": "user"}, "content": {"content_type": "text", "parts": ["Hi"]}}, "parent": null},
                "b": {"message": {"author": {"role": "assistant"}, "content": {"content_type": "text", "parts": ["Hello!"]}}, "parent": "a"}
            }
        }])
        .to_string();
        let path = directory.join("export.zip");
        fs::write(
            &path,
            crate::office::tests::zip(
                &[
                    ("chat.html", "<html/>"),
                    ("conversations.json", &conversations),
                ],
                &[],
            ),
        )
        .unwrap();
        let chats = import_into(&path, &directory.join("state.sqlite3")).unwrap();
        assert_eq!(chats[0].title, "Hello");
        assert_eq!(chats[0].messages[1].content, "Hello!");
        fs::write(&path, b"[1, 2]").unwrap();
        let error = import_into(&path, &directory.join("state.sqlite3")).err();
        assert!(error.unwrap().contains("ChatGPT"));
        fs::remove_dir_all(&directory).unwrap();
    }
    #[test]
    fn conversation_export_roundtrips_without_settings_or_credentials() {
        let directory = std::env::temp_dir().join(format!(
            "janus-archive-{}",
            crate::domain::execution::timestamp()
        ));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("conversations.json");
        let mut chat = Chat::new(1);
        chat.begin("Unicode 你好".into());
        export(&path, vec![chat]).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert!(json.get("settings").is_none());
        assert_eq!(
            import(&path).unwrap()[0].messages[0].content,
            "Unicode 你好"
        );
        assert_eq!(json["version"], VERSION);
        for version in [1, 3] {
            fs::write(&path, format!(r#"{{"version":{version},"chats":[]}}"#)).unwrap();
            assert!(import(&path).is_err());
        }
        fs::remove_dir_all(directory).unwrap();
    }
}
