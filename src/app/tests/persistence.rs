use super::*;

#[test]
fn stream_updates_after_a_background_snapshot_are_flushed_and_selection_keeps_history() {
    let mut app = app();
    let directory = attach_store(&mut app);
    let context = egui::Context::default();
    app.state.chats[0].begin("fixture question".into());
    let (cancel, _receiver) = oneshot::channel();
    app.active.insert(1, Active::reply(1, cancel));
    (app.emit)(Event::Delta {
        chat: 1,
        request: 1,
        text: "first".into(),
    });
    app.events();
    app.last_save = Instant::now() - Duration::from_secs(2);
    app.autosave_state(&context);
    assert!(!app.dirty);
    assert!(app.store.as_ref().unwrap().is_saving());
    (app.emit)(Event::Delta {
        chat: 1,
        request: 1,
        text: " second".into(),
    });
    app.events();
    assert!(app.dirty);
    app.save_state().unwrap();
    let state = app.store.as_ref().unwrap().load().unwrap();
    assert_eq!(state.chats[0].messages[1].content, "first second");
    app.new_chat();
    app.save_state().unwrap();
    app.select_chat(1);
    app.save_state().unwrap();
    let state = app.store.as_ref().unwrap().load().unwrap();
    assert_eq!(state.selected, Some(1));
    assert_eq!(state.chats[0].messages[1].content, "first second");
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn imported_conversations_receive_new_ids_and_stop_running_traces_without_replacing_existing_data()
{
    let mut app = app();
    let directory = attach_store(&mut app);
    let mut chat = Chat::new(1);
    chat.begin("Imported".into());
    chat.start_trace(1);
    chat.update_step(
        1,
        crate::domain::execution::Step::new(
            "model:1".into(),
            crate::domain::execution::StepKind::Model,
            "Model".into(),
        ),
    );
    app.import_chats(vec![chat]);
    assert_eq!(app.state.chats.len(), 2);
    assert_eq!(app.state.chats[0].draft, "保留的对话草稿");
    assert_ne!(app.state.chats[0].id, app.state.chats[1].id);
    assert_eq!(app.state.selected, Some(1));
    assert_eq!(
        app.state.chats[1].traces[0].steps[0].status,
        crate::domain::execution::StepStatus::Stopped
    );
    assert_eq!(app.store.as_ref().unwrap().load().unwrap().chats.len(), 2);
    std::fs::remove_dir_all(directory).unwrap();
}
