use super::*;
use crate::domain::CommandInvocation;

#[test]
fn command_metadata_roundtrips_separately_and_is_deleted_with_its_message() {
    let store = store();
    let mut state = SavedState::default();
    let mut chat = Chat::new(7);
    chat.begin_command(
        "小猫在睡觉".into(),
        Some(CommandInvocation {
            id: "writing/polish".into(),
            name: "润色".into(),
            prompt: "润色：{{input}}".into(),
        }),
    );
    chat.append_answer("回答");
    state.chats.push(chat);
    store.save(&state).unwrap();
    let mut restored = store.load().unwrap();
    assert_state(&restored, &state);
    let connection = Connection::open(&store.path).unwrap();
    assert_eq!(
        connection
            .query_row(
                "SELECT content FROM messages WHERE chat=7 AND position=0",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
        "小猫在睡觉"
    );
    restored.chats[0].restart_from(0, "小狗在玩耍").unwrap();
    store.save(&restored).unwrap();
    let mut loaded = store.load().unwrap();
    assert_eq!(loaded.chats[0].messages[0].content, "小狗在玩耍");
    assert_eq!(loaded.chats[0].context()[1].content, "润色：小狗在玩耍");
    let command = loaded.chats[0].commands[&0].clone();
    loaded.chats[0].begin_command("稍后丢弃".into(), Some(command));
    store.save(&loaded).unwrap();
    loaded.chats[0].restart_from(0, "小猫又醒了").unwrap();
    store.save(&loaded).unwrap();
    assert_eq!(
        connection
            .query_row("SELECT count(*) FROM message_commands", [], |row| row
                .get::<_, usize>(0))
            .unwrap(),
        1
    );
    loaded.chats.clear();
    store.save(&loaded).unwrap();
    assert_eq!(
        connection
            .query_row("SELECT count(*) FROM message_commands", [], |row| row
                .get::<_, usize>(0))
            .unwrap(),
        0
    );
    drop(connection);
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}
