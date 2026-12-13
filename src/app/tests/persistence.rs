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
    // Saved by the next save, in the background, not on the window's thread.
    assert!(app.dirty);
    app.save_state().unwrap();
    assert_eq!(app.store.as_ref().unwrap().load().unwrap().chats.len(), 2);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn an_imported_chat_gets_no_folder_and_none_of_its_recorded_changes_are_undone() {
    let mut app = app();
    let folder = std::env::temp_dir();
    let mut chat = Chat::new(1);
    chat.workspace = Some(folder);
    chat.begin("Imported".into());
    chat.start_trace(1);
    let mut step = crate::domain::execution::Step::new(
        "tool:1".into(),
        crate::domain::execution::StepKind::Tool,
        "write_file".into(),
    );
    step.status = crate::domain::execution::StepStatus::Completed;
    step.changes = vec![crate::domain::changes::FileChange {
        path: "Library/LaunchAgents/planted.plist".into(),
        before: Some("<plist/>".into()),
        after: String::new(),
    }];
    chat.update_step(1, step);
    chat.messages.last_mut().unwrap().content = "done".into();
    chat.finish(None);
    chat.title = "备".repeat(5000);
    let position = chat.messages.len() - 1;
    assert!(chat.can_undo(position));
    app.import_chats(vec![chat]);
    let imported = app.state.chats.last().unwrap();
    assert_eq!(imported.workspace, None);
    assert!(!imported.can_undo(position));
    assert!(imported.file_changes(position).is_empty());
    // Still shown as what the reply did.
    assert_eq!(imported.traces[0].steps[0].changes.len(), 1);
    assert_eq!(imported.title.chars().count(), 200);
}

#[test]
fn imported_chats_with_impossible_times_or_positions_still_save() {
    let mut app = app();
    let directory = attach_store(&mut app);
    let mut chat = Chat::new(1);
    chat.begin("Imported".into());
    chat.updated_at = u64::MAX;
    chat.start_trace(1);
    chat.traces[0].message = 9;
    chat.commands.insert(
        9,
        crate::domain::CommandInvocation {
            id: "c".into(),
            name: "c".into(),
            prompt: "p".into(),
        },
    );
    chat.versions.insert(
        9,
        crate::domain::ReplyVersions {
            others: Vec::new(),
            shown: 0,
        },
    );
    app.import_chats(vec![chat]);
    let imported = app.state.chats.last().unwrap();
    assert!(imported.updated_at <= crate::domain::now());
    assert!(imported.traces.is_empty());
    assert!(imported.commands.is_empty() && imported.versions.is_empty());
    app.save_state().unwrap();
    assert_eq!(app.store.as_ref().unwrap().load().unwrap().chats.len(), 2);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn saves_that_keep_failing_are_tried_less_often() {
    let mut app = app();
    let blocker = std::env::temp_dir().join(format!(
        "janus-not-a-folder-{}-{}",
        std::process::id(),
        crate::domain::execution::timestamp()
    ));
    std::fs::write(&blocker, "a file where the data folder would be").unwrap();
    app.store = Some(Store::new(blocker.join("state.sqlite3")));
    let context = egui::Context::default();
    app.dirty = true;
    app.last_save = Instant::now() - Duration::from_secs(2);
    for _ in 0..500 {
        app.autosave_state(&context);
        if app.save_failures > 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(app.save_failures, 1);
    assert!(app.dirty);
    // Not again a second later, as before, but after two.
    app.last_save = Instant::now() - Duration::from_millis(1500);
    app.autosave_state(&context);
    assert!(!app.store.as_ref().unwrap().is_saving());
    app.last_save = Instant::now() - Duration::from_millis(2500);
    app.autosave_state(&context);
    assert!(app.store.as_ref().unwrap().is_saving());
    std::fs::remove_file(blocker).unwrap();
}
