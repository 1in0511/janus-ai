use super::*;
use crate::{
    domain::{Chat, SavedState},
    storage::{Store, archive},
};

fn store() -> Store {
    Store::new(
        std::env::temp_dir()
            .join(format!(
                "janus-attachments-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ))
            .join("state.sqlite3"),
    )
}

#[test]
fn files_are_owned_and_survive_restart_retry_and_portable_export() {
    let store = store();
    let repository = Repository::new(&store.path);
    fs::create_dir_all(store.path.parent().unwrap()).unwrap();
    let original = store.path.with_file_name("original.rs");
    fs::write(&original, "fn main() { println!(\"你好\"); }\n").unwrap();
    let attachment = repository.add_file(&original).unwrap();
    fs::remove_file(&original).unwrap();
    let mut chat = Chat::new(1);
    chat.draft_attachments.push(attachment);
    let messages = chat.begin(String::new());
    assert_eq!(chat.title, "original.rs");
    assert_eq!(messages.last().unwrap().attachments.len(), 1);
    chat.append_answer("done");
    chat.draft_attachments
        .push(repository.add_bytes("draft.txt", b"unsent draft").unwrap());
    chat.restart_from(0, "").unwrap();
    let request = chat.context();
    assert_eq!(request.last().unwrap().attachments[0].name, "original.rs");
    assert_eq!(chat.draft_attachments[0].name, "draft.txt");
    let mut state = SavedState {
        chats: vec![chat],
        ..Default::default()
    };
    store.save(&state).unwrap();
    let loaded = store.load().unwrap();
    assert_eq!(loaded.chats[0].messages[0].attachments.len(), 1);
    assert!(loaded.chats[0].messages[0].attachments[0].data.is_none());
    let database = fs::read(&store.path).unwrap();
    assert!(
        !database
            .windows(b"println!".len())
            .any(|bytes| bytes == b"println!")
    );
    let export = store.path.with_file_name("backup.json");
    archive::export(&export, loaded.chats).unwrap();
    // A backup is portable: remove originals, then import into another data root.
    fs::remove_dir_all(store.path.with_file_name("attachments")).unwrap();
    let other = store.path.with_file_name("other").join("state.sqlite3");
    let imported = archive::import_into(&export, &other).unwrap();
    let mut attachment = imported[0].messages[0].attachments[0].clone();
    hydrate(&mut attachment).unwrap();
    assert!(attachment.text().unwrap().contains("你好"));
    state.chats[0].draft_attachments.clear();
    state.chats[0].touch();
    store.save(&state).unwrap();
    assert!(store.load().unwrap().chats[0].draft_attachments.is_empty());
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn inputs_are_bounded_validated_and_never_trust_serialized_paths() {
    let store = store();
    let repository = Repository::new(&store.path);
    assert!(repository.add_bytes("binary.bin", &[0, 1, 2]).is_err());
    assert!(repository.add_bytes("bad.pdf", b"not a PDF").is_err());
    assert!(
        repository
            .add_bytes("large.txt", &vec![b'x'; MAX_TEXT_BYTES + 1])
            .is_err()
    );
    let mut file = repository.add_bytes("source.txt", b"hello").unwrap();
    let mut metadata = serde_json::to_value(&file).unwrap();
    metadata["path"] = serde_json::json!("/etc/passwd");
    let mut restored: Attachment = serde_json::from_value(metadata).unwrap();
    assert!(restored.path.is_none());
    restored.id = "../../etc/passwd".into();
    assert!(repository.bind(&mut restored).is_err());
    assert!(check_count(&vec![file.clone(); MAX_ATTACHMENTS], &[file.clone()]).is_err());
    fs::write(file.path.as_ref().unwrap().as_ref(), b"changed").unwrap();
    assert!(hydrate(&mut file).is_err());
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}
