use super::*;

fn count(connection: &Connection) -> usize {
    connection
        .query_row("SELECT count(*) FROM reply_versions", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn earlier_replies_are_saved_follow_the_one_shown_and_go_with_their_message() {
    let store = store();
    let mut state = SavedState::default();
    let mut chat = Chat::new(7);
    chat.begin("讲个故事".into());
    chat.append_answer("第一个故事");
    for story in ["第二个故事", "第三个故事"] {
        chat.restart_from(0, "讲个故事").unwrap();
        chat.append_answer(story);
    }
    state.chats.push(chat);
    store.save(&state).unwrap();
    let mut restored = store.load().unwrap();
    assert_state(&restored, &state);
    assert_eq!(restored.chats[0].versions[&0].count(), 3);

    // Going back to the first is saved with the rest of the chat.
    assert!(restored.chats[0].show_reply(0, 0));
    store.save(&restored).unwrap();
    let loaded = store.load().unwrap();
    assert_state(&loaded, &restored);
    assert_eq!(loaded.chats[0].messages[1].content, "第一个故事");
    assert_eq!(loaded.chats[0].versions[&0].shown, 0);

    // Asking something else lets them go.
    let connection = Connection::open(&store.path).unwrap();
    assert_eq!(count(&connection), 1);
    restored.chats[0].restart_from(0, "讲个笑话").unwrap();
    store.save(&restored).unwrap();
    assert_eq!(count(&connection), 0);
    assert!(store.load().unwrap().chats[0].versions.is_empty());
    drop(connection);
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}
