use super::*;
use crate::domain::{Message, Role};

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

fn step(id: &str) -> Step {
    let mut step = Step::new(id.into(), StepKind::Model, "Model".into());
    step.finish(StepStatus::Completed, "done");
    step
}

#[test]
fn going_back_to_a_reply_in_the_middle_keeps_every_reply_s_steps() {
    let store = store();
    let mut state = SavedState::default();
    let mut chat = Chat::new(1);
    // An imported exchange: a reply with no steps.
    chat.messages.push(Message::text(Role::User, "q"));
    chat.messages
        .push(Message::text(Role::Assistant, "imported answer"));
    chat.touch();
    state.chats.push(chat);
    state.selected = Some(1);
    store.save(&state).unwrap();
    let chat = &mut state.chats[0];
    // Regenerate it.
    chat.restart_from(0, "q").unwrap();
    chat.start_trace(1);
    chat.update_step(1, step("model-1"));
    chat.append_answer("new answer");
    store.save(&state).unwrap();
    // Keep chatting, with steps.
    let chat = &mut state.chats[0];
    chat.begin("q2".into());
    chat.start_trace(2);
    chat.update_step(2, step("model-2"));
    chat.append_answer("answer 2");
    store.save(&state).unwrap();
    assert_state(&Store::new(store.path.clone()).load().unwrap(), &state);
    // Go back to the imported reply in the middle.
    assert!(state.chats[0].show_reply(0, 0));
    store.save(&state).unwrap();
    let loaded = Store::new(store.path.clone()).load().unwrap();
    assert_state(&loaded, &state);
}

#[test]
fn going_back_to_a_reply_then_editing_a_later_question_keeps_the_steps() {
    let store = store();
    let mut state = SavedState::default();
    let mut chat = Chat::new(1);
    chat.begin("q".into());
    chat.start_trace(1);
    chat.update_step(1, step("model-1"));
    chat.append_answer("first");
    chat.restart_from(0, "q").unwrap();
    // A reply that failed before its model step but said something: no steps.
    chat.append_answer("second, no steps");
    chat.begin("q2".into());
    chat.start_trace(2);
    chat.update_step(2, step("model-2"));
    chat.append_answer("answer 2");
    state.chats.push(chat);
    store.save(&state).unwrap();
    // Show the first reply (with steps) while the shown one has none: a trace is pushed at the end.
    assert!(state.chats[0].show_reply(0, 0));
    store.save(&state).unwrap();
    assert_state(&Store::new(store.path.clone()).load().unwrap(), &state);
    // Edit the second question.
    state.chats[0].restart_from(2, "q2 edited").unwrap();
    state.chats[0].start_trace(3);
    state.chats[0].update_step(3, step("model-3"));
    state.chats[0].append_answer("answer 3");
    store.save(&state).unwrap();
    let loaded = Store::new(store.path.clone()).load().unwrap();
    assert_state(&loaded, &state);
}
