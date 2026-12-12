use super::*;
#[test]
fn usage_snapshots_survive_restart_without_rewriting_history() {
    use crate::domain::context::{ContextUsage, UsageSource};
    let store = store();
    let state = fixture();
    store.save(&state).unwrap();
    let connection = Connection::open(&store.path).unwrap();
    connection.execute_batch("CREATE TABLE audit(kind TEXT); CREATE TRIGGER changed_message AFTER UPDATE ON messages BEGIN INSERT INTO audit VALUES('message'); END;").unwrap();
    let mut state = store.load().unwrap();
    assert!(state.chats[0].context_usage.is_none());
    state.chats[0].context_usage = Some(ContextUsage::new(
        &state.settings,
        1200,
        UsageSource::Reported,
    ));
    state.chats[0].touch();
    store.save(&state).unwrap();
    let mut restored = Store::new(store.path.clone()).load().unwrap();
    assert_state(&restored, &state);
    assert_eq!(
        connection
            .query_row("SELECT count(*) FROM audit", [], |r| r.get::<_, usize>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        connection
            .query_row("PRAGMA user_version", [], |r| r.get::<_, usize>(0))
            .unwrap(),
        10
    );
    restored.chats[0].restart_from(0, "Edited request").unwrap();
    assert!(restored.chats[0].context_usage.is_none());
    store.save(&restored).unwrap();
    assert_eq!(
        connection
            .query_row("SELECT count(*) FROM context_usage", [], |r| r
                .get::<_, usize>(0))
            .unwrap(),
        0
    );
    restored.chats[0].context_usage = state.chats[0].context_usage.clone();
    restored.chats[0].touch();
    store.save(&restored).unwrap();
    restored.chats.clear();
    store.save(&restored).unwrap();
    assert_eq!(
        connection
            .query_row("SELECT count(*) FROM context_usage", [], |r| r
                .get::<_, usize>(0))
            .unwrap(),
        0
    );
    drop(connection);
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn a_database_of_another_schema_version_is_refused_not_rewritten() {
    let store = store();
    store.save(&fixture()).unwrap();
    let db = Connection::open(&store.path).unwrap();
    db.execute_batch("PRAGMA user_version=4;").unwrap();
    let error = store.load().err().unwrap();
    assert!(
        error.to_string().contains("无法识别的数据版本 4"),
        "{error}"
    );
    assert!(store.save(&fixture()).is_err());
    // A newer version names the cause the user can act on.
    db.execute_batch("PRAGMA user_version=99;").unwrap();
    let error = store.load().err().unwrap();
    assert!(error.to_string().contains("请升级 Janus"), "{error}");
    drop(db);
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}
