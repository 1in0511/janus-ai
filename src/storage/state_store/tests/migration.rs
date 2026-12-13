use super::*;

/// The tables as version 6 made them, before chats could be pinned.
const VERSION_6: &str = "
CREATE TABLE app (id INTEGER PRIMARY KEY CHECK(id=1), settings TEXT NOT NULL, selected INTEGER, sidebar INTEGER NOT NULL);
CREATE TABLE chats (id INTEGER PRIMARY KEY, ordinal INTEGER NOT NULL, title TEXT NOT NULL, updated_at INTEGER NOT NULL, draft TEXT NOT NULL, workspace TEXT);
CREATE TABLE messages (chat INTEGER NOT NULL REFERENCES chats(id) ON DELETE CASCADE, position INTEGER NOT NULL, role TEXT NOT NULL, content TEXT NOT NULL, reasoning TEXT, PRIMARY KEY(chat, position));
CREATE TABLE traces (chat INTEGER NOT NULL REFERENCES chats(id) ON DELETE CASCADE, position INTEGER NOT NULL, message INTEGER NOT NULL, request INTEGER NOT NULL, PRIMARY KEY(chat, position));
CREATE TABLE steps (chat INTEGER NOT NULL, trace INTEGER NOT NULL, position INTEGER NOT NULL, payload TEXT NOT NULL, PRIMARY KEY(chat, trace, position), FOREIGN KEY(chat, trace) REFERENCES traces(chat, position) ON DELETE CASCADE);
CREATE TABLE context_usage (chat INTEGER PRIMARY KEY REFERENCES chats(id) ON DELETE CASCADE, payload TEXT NOT NULL);
CREATE TABLE attachments (chat INTEGER NOT NULL REFERENCES chats(id) ON DELETE CASCADE, message INTEGER NOT NULL, position INTEGER NOT NULL, metadata TEXT NOT NULL, PRIMARY KEY(chat,message,position));
CREATE TABLE message_commands (chat INTEGER NOT NULL, position INTEGER NOT NULL, payload TEXT NOT NULL, PRIMARY KEY(chat, position), FOREIGN KEY(chat, position) REFERENCES messages(chat, position) ON DELETE CASCADE);
PRAGMA user_version=6;";

#[test]
fn data_saved_before_pinning_opens_and_a_pin_survives_a_restart() {
    let store = store();
    fs::create_dir_all(store.path.parent().unwrap()).unwrap();
    let db = Connection::open(&store.path).unwrap();
    db.execute_batch(VERSION_6).unwrap();
    db.execute(
        "INSERT INTO app VALUES(1,?1,7,1)",
        [serde_json::to_string(&SavedState::default().settings).unwrap()],
    )
    .unwrap();
    db.execute("INSERT INTO chats VALUES(7,0,'旧对话',1,'',NULL)", [])
        .unwrap();
    db.execute(
        "INSERT INTO messages VALUES(7,0,'\"user\"','你好',NULL)",
        [],
    )
    .unwrap();
    let mut state = store.load().unwrap();
    assert_eq!(state.chats.len(), 1);
    assert_eq!(state.chats[0].title, "旧对话");
    assert_eq!(state.chats[0].messages[0].content, "你好");
    assert!(!state.chats[0].pinned);
    let version = |db: &Connection| db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0));
    assert_eq!(version(&db).unwrap(), 10);
    // The file as 1.0 left it stays beside it, for going back to that version.
    let before = Connection::open(
        store
            .path
            .with_file_name("backups")
            .join("before-upgrade-v6.sqlite3"),
    )
    .unwrap();
    assert_eq!(version(&before).unwrap(), 6);
    let title: String = before
        .query_row("SELECT title FROM chats", [], |row| row.get(0))
        .unwrap();
    assert_eq!(title, "旧对话");
    drop(before);
    state.chats[0].pinned = true;
    state.chats[0].touch();
    store.save(&state).unwrap();
    let restored = Store::new(store.path.clone()).load().unwrap();
    assert!(restored.chats[0].pinned);
    assert_state(&restored, &state);
    // Opening it again changes nothing more.
    assert_eq!(version(&db).unwrap(), 10);
    drop(db);
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn pinned_data_from_before_suggested_titles_opens_and_keeps_the_mark_and_later_fields() {
    let store = store();
    fs::create_dir_all(store.path.parent().unwrap()).unwrap();
    let db = Connection::open(&store.path).unwrap();
    db.execute_batch(VERSION_6).unwrap();
    db.execute_batch(
        "ALTER TABLE chats ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0; PRAGMA user_version=7;",
    )
    .unwrap();
    db.execute(
        "INSERT INTO app VALUES(1,?1,7,1)",
        [serde_json::to_string(&SavedState::default().settings).unwrap()],
    )
    .unwrap();
    db.execute("INSERT INTO chats VALUES(7,0,'置顶的对话',1,'',NULL,1)", [])
        .unwrap();
    let mut state = store.load().unwrap();
    assert!(state.chats[0].pinned);
    assert!(!state.chats[0].title_generated);
    let version = |db: &Connection| db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0));
    assert_eq!(version(&db).unwrap(), 10);
    assert!(state.chats[0].instructions.is_empty());
    state.chats[0].title = "Suggested".into();
    state.chats[0].title_generated = true;
    state.chats[0].instructions = "Answer as a ship's cook.".into();
    state.chats[0].touch();
    store.save(&state).unwrap();
    let restored = Store::new(store.path.clone()).load().unwrap();
    assert_eq!(restored.chats[0].title, "Suggested");
    assert!(restored.chats[0].title_generated && restored.chats[0].pinned);
    assert_eq!(restored.chats[0].instructions, "Answer as a ship's cook.");
    // Clearing them is saved too.
    let mut state = restored;
    state.chats[0].instructions.clear();
    state.chats[0].touch();
    store.save(&state).unwrap();
    let restored = Store::new(store.path.clone()).load().unwrap();
    assert!(restored.chats[0].instructions.is_empty());
    drop(db);
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[cfg(unix)]
#[test]
fn data_from_before_pinning_that_cannot_be_written_is_still_read() {
    use std::os::unix::fs::PermissionsExt;
    let store = store();
    fs::create_dir_all(store.path.parent().unwrap()).unwrap();
    let db = Connection::open(&store.path).unwrap();
    db.execute_batch(VERSION_6).unwrap();
    db.execute(
        "INSERT INTO app VALUES(1,?1,7,1)",
        [serde_json::to_string(&SavedState::default().settings).unwrap()],
    )
    .unwrap();
    db.execute("INSERT INTO chats VALUES(7,0,'只读对话',1,'',NULL)", [])
        .unwrap();
    drop(db);
    fs::set_permissions(&store.path, fs::Permissions::from_mode(0o444)).unwrap();
    let state = store.load().unwrap();
    assert_eq!(state.chats[0].title, "只读对话");
    assert!(!state.chats[0].pinned);
    assert!(store.save(&state).is_err(), "saving says it cannot");
    let version = Connection::open(&store.path)
        .unwrap()
        .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
        .unwrap();
    assert_eq!(version, 6, "left as it was");
    fs::set_permissions(&store.path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn data_from_a_newer_janus_is_told_apart_from_damaged_data() {
    let store = store();
    store.save(&fixture()).unwrap();
    Connection::open(&store.path)
        .unwrap()
        .execute_batch(&format!("PRAGMA user_version={};", database::VERSION + 1))
        .unwrap();
    let error = Store::new(store.path.clone()).load().err().unwrap();
    assert_eq!(error.kind(), std::io::ErrorKind::Unsupported);
    assert!(error.to_string().contains("Janus"), "{error}");
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}
