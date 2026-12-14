use super::*;
mod attachments;
mod backups;
#[cfg(unix)]
mod bench;
mod commands;
mod context;
mod faults;
mod migration;
mod recovery;
mod versions;
use crate::domain::{
    Chat,
    execution::{Step, StepKind, StepStatus},
};
use rusqlite::Connection;
use std::fs;

fn store() -> Store {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    Store::new(
        std::env::temp_dir()
            .join(format!(
                "janus-store-{}-{}-{}",
                std::process::id(),
                crate::domain::execution::timestamp(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ))
            .join("state.sqlite3"),
    )
}

fn fixture() -> SavedState {
    let mut state = SavedState::default();
    state.settings.api_key = "local-fixture-key".into();
    let mut chat = Chat::new(7);
    chat.begin("你好，测试数据库".into());
    chat.start_trace(1);
    let mut step = Step::new("read".into(), StepKind::Tool, "读取文件".into());
    step.output = "example content".into();
    step.finish(StepStatus::Completed, "完成");
    chat.update_step(1, step);
    chat.messages.last_mut().unwrap().content = "```rust\nfn main() {}\n```".into();
    chat.messages.last_mut().unwrap().reasoning_content = Some("fixture reasoning".into());
    chat.draft = "草稿".into();
    chat.workspace = Some(std::env::temp_dir());
    state.chats.push(chat);
    state.selected = Some(7);
    state.sidebar_open = true;
    state
}

fn assert_state(actual: &SavedState, expected: &SavedState) {
    assert_eq!(
        serde_json::to_value(actual).unwrap(),
        serde_json::to_value(expected).unwrap()
    );
}

#[test]
fn local_storage_preserves_chats_and_keys_and_persists_key_removal() {
    let store = store();
    let mut state = fixture();
    store.save(&state).unwrap();
    assert_state(&store.load().unwrap(), &state);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&store.path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(store.path.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }
    state.settings.api_key.clear();
    store.save(&state).unwrap();
    assert!(store.load().unwrap().settings.api_key.is_empty());
    assert!(
        !fs::read(&store.path)
            .unwrap()
            .windows(b"local-fixture-key".len())
            .any(|s| s == b"local-fixture-key")
    );
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn json_files_are_not_imported_or_modified() {
    let store = store();
    let directory = store.path.parent().unwrap();
    fs::create_dir_all(directory).unwrap();
    let json = directory.join("state.json");
    let bytes = serde_json::to_vec(&fixture()).unwrap();
    fs::write(&json, &bytes).unwrap();
    assert_state(&store.load().unwrap(), &SavedState::default());
    assert!(!store.path.exists());
    store.save(&SavedState::default()).unwrap();
    assert_state(&store.load().unwrap(), &SavedState::default());
    assert_eq!(fs::read(json).unwrap(), bytes);
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn a_file_a_first_save_left_empty_is_no_history_and_saves_again() {
    for written in [false, true] {
        let store = store();
        let directory = store.path.parent().unwrap();
        fs::create_dir_all(directory).unwrap();
        if written {
            // A database with no tables and no version, as a first save rolled back.
            Connection::open(&store.path)
                .unwrap()
                .execute_batch("CREATE TABLE t(x); DROP TABLE t;")
                .unwrap();
        } else {
            fs::write(&store.path, b"").unwrap();
        }
        let loaded = store.load().expect("an empty file is read as no history");
        assert!(loaded.chats.is_empty());
        let state = fixture();
        store.save(&state).unwrap();
        assert_state(&store.load().unwrap(), &state);
        fs::remove_dir_all(directory).unwrap();
    }
}

#[test]
fn invalid_or_unsupported_databases_are_not_overwritten() {
    for version in [None, Some(1), Some(2), Some(3), Some(99)] {
        let store = store();
        let directory = store.path.parent().unwrap();
        fs::create_dir_all(directory).unwrap();
        if let Some(version) = version {
            Connection::open(&store.path)
                .unwrap()
                .pragma_update(None, "user_version", version)
                .unwrap();
        } else {
            fs::write(&store.path, b"invalid database").unwrap();
        }
        let bytes = fs::read(&store.path).unwrap();
        assert!(store.load().is_err());
        assert!(store.save(&fixture()).is_err());
        assert_eq!(fs::read(&store.path).unwrap(), bytes);
        fs::remove_dir_all(directory).unwrap();
    }
}

#[test]
fn selection_writes_no_history_and_edits_update_only_changed_message_rows() {
    let store = store();
    let mut state = fixture();
    store.save(&state).unwrap();
    let connection = Connection::open(&store.path).unwrap();
    connection.execute_batch("CREATE TABLE audit(kind TEXT); CREATE TRIGGER changed_message AFTER UPDATE ON messages BEGIN INSERT INTO audit VALUES('message'); END; CREATE TRIGGER changed_step AFTER UPDATE ON steps BEGIN INSERT INTO audit VALUES('step'); END;").unwrap();
    // Changed here to watch the saves, as Janus would not take another program's change.
    database::note_stamp(&store.path, &store.stamp);
    state.selected = None;
    state.sidebar_open = false;
    assert!(store.batch(&state).chats.is_empty());
    store.save(&state).unwrap();
    assert_eq!(
        connection
            .query_row("SELECT count(*) FROM audit", [], |r| r.get::<_, usize>(0))
            .unwrap(),
        0
    );
    state.chats[0].append_answer(" changed");
    store.save(&state).unwrap();
    assert_eq!(
        connection
            .query_row("SELECT count(*) FROM audit", [], |r| r.get::<_, usize>(0))
            .unwrap(),
        1
    );
    assert_state(&store.load().unwrap(), &state);
    state.chats[0].restart_from(0, "edit").unwrap();
    store.save(&state).unwrap();
    assert_state(&store.load().unwrap(), &state);
    let removed = state.chats.remove(0);
    store.save(&state).unwrap();
    assert_eq!(
        connection
            .query_row("SELECT count(*) FROM steps", [], |r| r.get::<_, usize>(0))
            .unwrap(),
        0
    );
    state.chats.push(removed);
    store.save(&state).unwrap();
    assert_state(&store.load().unwrap(), &state);
    drop(connection);
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn failed_transaction_rolls_back_all_tables_and_background_save_can_retry() {
    let store = store();
    let original = fixture();
    store.save(&original).unwrap();
    let connection = Connection::open(&store.path).unwrap();
    connection.execute_batch("CREATE TRIGGER reject_message BEFORE UPDATE ON messages BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;").unwrap();
    let mut changed = fixture();
    changed.settings.model = "new-model".into();
    changed.chats[0].append_answer("new reply");
    assert!(store.save_background(&changed));
    assert!(!store.save_background(&changed)); // bounded queue, never accumulate snapshots
    assert!(store.wait().is_err());
    assert_state(&database::load(&store.path).unwrap(), &original);
    connection
        .execute_batch("DROP TRIGGER reject_message")
        .unwrap();
    store.save(&changed).unwrap();
    assert_state(&store.load().unwrap(), &changed);
    drop(connection);
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn background_writes_cannot_overwrite_newer_settings_on_flush() {
    let store = store();
    let mut state = fixture();
    assert!(store.save_background(&state));
    state.settings.api_key = "new-key".into();
    state.chats[0].begin("next turn".into());
    store.save(&state).unwrap();
    assert_state(&store.load().unwrap(), &state);
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn loaded_rows_track_streaming_edits_during_background_saves_and_trace_replacement() {
    let store = store();
    store.save(&fixture()).unwrap();
    let mut state = store.load().unwrap();
    state.chats[0].append_answer(" first");
    assert!(store.save_background(&state));
    state.chats[0].append_answer(" second");
    store.wait().unwrap();
    assert!(store.save_background(&state));
    store.wait().unwrap();
    assert_state(&database::load(&store.path).unwrap(), &state);

    state.chats[0].start_trace(2);
    store.save(&state).unwrap();
    assert_state(&database::load(&store.path).unwrap(), &state);
    let mut step = Step::new("replacement".into(), StepKind::Tool, "替换".into());
    step.finish(StepStatus::Completed, "完成");
    state.chats[0].update_step(2, step);
    store.save(&state).unwrap();
    assert_state(&database::load(&store.path).unwrap(), &state);
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn each_workspace_keeps_its_command_home_beside_a_separate_data_directory() {
    let store = store();
    let base = store.path.parent().unwrap().join("sandbox");
    let first = store.sandbox_directory(Path::new("/projects/网站 app"));
    let again = store.sandbox_directory(Path::new("/projects/网站 app"));
    let other = store.sandbox_directory(Path::new("/elsewhere/网站 app"));
    assert_eq!(first, again);
    assert_ne!(first, other);
    assert_eq!(first.parent(), Some(base.as_path()));
    let name = first.file_name().unwrap().to_str().unwrap();
    assert!(name.starts_with("网站app-"), "{name}");
    assert_eq!(name.len(), "网站app-".len() + 16);
}

#[test]
fn a_chat_mended_as_it_loads_is_saved_mended_and_keeps_the_traces_after_the_damage() {
    let store = store();
    let mut state = SavedState::default();
    let mut chat = Chat::new(7);
    for request in 1..=3 {
        chat.begin(format!("第 {request} 个问题"));
        chat.start_trace(request);
        let mut step = Step::new(format!("read-{request}"), StepKind::Tool, "读取文件".into());
        step.output = format!("output {request}");
        step.finish(StepStatus::Completed, "完成");
        chat.update_step(request, step);
    }
    state.chats.push(chat);
    store.save(&state).unwrap();
    // A damaged file: the second trace names a message that is not there.
    Connection::open(&store.path)
        .unwrap()
        .execute(
            "UPDATE traces SET message = 99 WHERE chat = 7 AND position = 1",
            [],
        )
        .unwrap();

    let mut loaded = store.load().unwrap();
    for chat in &mut loaded.chats {
        chat.mend();
    }
    // The next request adds a trace where the third one was.
    let chat = &mut loaded.chats[0];
    chat.begin("第 4 个问题".into());
    chat.start_trace(4);
    chat.update_step(
        4,
        Step::new("read-4".into(), StepKind::Tool, "读取文件".into()),
    );
    store.save(&loaded).unwrap();

    let reloaded = store.load().unwrap();
    let traces: Vec<_> = reloaded.chats[0]
        .traces
        .iter()
        .map(|trace| (trace.request, trace.steps[0].id.clone()))
        .collect();
    assert_eq!(
        traces,
        [
            (1, "read-1".to_owned()),
            (3, "read-3".to_owned()),
            (4, "read-4".to_owned())
        ]
    );
    assert_eq!(reloaded.chats[0].traces[1].steps[0].output, "output 3");
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}
