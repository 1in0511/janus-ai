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
    chat.update_step(1, step.clone());
    chat.messages.last_mut().unwrap().content = "done".into();
    chat.finish(None);
    chat.title = "备".repeat(5000);
    // An earlier reply to the message, with a step the file says is still running.
    step.status = crate::domain::execution::StepStatus::Running;
    chat.versions.insert(
        0,
        crate::domain::ReplyVersions {
            others: vec![crate::domain::ReplyVersion {
                content: "earlier".into(),
                reasoning: None,
                steps: vec![step],
            }],
            shown: 1,
        },
    );
    let position = chat.messages.len() - 1;
    assert!(chat.can_undo(position));
    app.import_chats(vec![chat]);
    let imported = app.state.chats.last_mut().unwrap();
    assert_eq!(imported.workspace, None);
    assert!(!imported.can_undo(position));
    assert!(imported.file_changes(position).is_empty());
    // Still shown as what the reply did.
    assert_eq!(imported.traces[0].steps[0].changes.len(), 1);
    assert_eq!(imported.title.chars().count(), 200);
    // Nor are those of the earlier reply, once it is shown, which ran no longer.
    imported.workspace = Some(std::env::temp_dir());
    assert!(imported.show_reply(0, 0));
    assert_eq!(imported.messages[position].content, "earlier");
    assert!(!imported.can_undo(position));
    assert_eq!(
        imported.traces[0].steps[0].status,
        crate::domain::execution::StepStatus::Stopped
    );
}

#[test]
fn a_damaged_chat_is_imported_and_drawn_with_what_does_not_fit_left_out() {
    use crate::domain::{ReplyVersion, ReplyVersions, Role, execution::Trace};
    let mut app = app();
    let mut chat = Chat::new(1);
    for (role, text) in [(Role::User, "问题"), (Role::Assistant, "回答")] {
        chat.messages.push(crate::domain::Message::text(role, text));
    }
    chat.versions.insert(
        0,
        ReplyVersions {
            others: vec![ReplyVersion {
                content: "older".into(),
                ..Default::default()
            }],
            shown: usize::MAX,
        },
    );
    chat.traces.push(Trace {
        message: 999,
        request: 1,
        steps: Vec::new(),
    });
    app.import_chats(vec![chat]);
    let imported = app.state.chats.last().unwrap();
    assert!(imported.traces.is_empty());
    app.state.selected = Some(imported.id);
    let context = egui::Context::default();
    theme::apply(&context);
    chat_frame(&mut app, &context, vec![]);
    let output = chat_frame(&mut app, &context, vec![]);
    assert!(
        output.shapes.iter().any(|shape| matches!(&shape.shape,
            egui::Shape::Text(text) if text.galley.job.text == "2 / 2")),
        "the reply shown is the last of two"
    );
}

#[test]
fn chats_already_here_are_not_imported_again() {
    let mut app = app();
    let said = |lines: &[&str]| {
        let mut chat = Chat::new(1);
        for (at, line) in lines.iter().enumerate() {
            let role = match at % 2 {
                0 => crate::domain::Role::User,
                _ => crate::domain::Role::Assistant,
            };
            chat.messages
                .push(crate::domain::Message::text(role, *line));
        }
        chat
    };
    let toast = |app: &JanusApp| app.toast.as_ref().unwrap().message.clone();
    // A file that holds the same chat twice adds it once.
    app.import_chats(vec![said(&["hi", "hello"]), said(&["hi", "hello"])]);
    assert_eq!(app.state.chats.len(), 2);
    assert!(toast(&app).contains("1 个对话"), "{}", toast(&app));
    // The chat went on here, then the backup was imported again: nothing comes back.
    app.state.chats[1]
        .messages
        .push(crate::domain::Message::text(
            crate::domain::Role::User,
            "more",
        ));
    app.import_chats(vec![said(&["hi", "hello"])]);
    assert_eq!(app.state.chats.len(), 2);
    assert!(toast(&app).contains("都已经在"), "{}", toast(&app));
    // A chat that says something else, or the same opening said by the other side, is
    // added.
    app.import_chats(vec![
        said(&["hi", "hello"]),
        said(&["hi", "bye"]),
        said(&["hi", "hello", "more", "and more"]),
    ]);
    assert_eq!(app.state.chats.len(), 4);
    assert!(toast(&app).contains("1 个已经在这里"), "{}", toast(&app));
    let mut other = said(&["hi"]);
    other.messages[0].role = crate::domain::Role::Assistant;
    app.import_chats(vec![other]);
    assert_eq!(app.state.chats.len(), 5);
    // A branch made from a chat comes beside it in the file, and both are added.
    app.import_chats(vec![
        said(&["branched", "from here", "and on"]),
        said(&["branched", "from here"]),
    ]);
    assert_eq!(app.state.chats.len(), 7);
    // Imported again, neither is.
    app.import_chats(vec![
        said(&["branched", "from here", "and on"]),
        said(&["branched", "from here"]),
    ]);
    assert_eq!(app.state.chats.len(), 7);
    // A file of more chats than one import takes says how many older ones stayed out.
    app.import(crate::storage::archive::ImportedChats {
        chats: vec![said(&["newest"])],
        older: 3,
    });
    assert_eq!(app.state.chats.len(), 8);
    assert!(
        toast(&app).contains("更早的 3 个对话没有导入"),
        "{}",
        toast(&app)
    );
    // Nor is one whose role to play, attachments or earlier replies are not here.
    let mut card = said(&["hi"]);
    card.instructions = "You are a ship's cat.".into();
    let mut attached = said(&["hi"]);
    attached.messages[0]
        .attachments
        .push(crate::domain::attachment::Attachment {
            id: "a".into(),
            name: "notes.txt".into(),
            media_type: "text/plain".into(),
            byte_len: 5,
            path: None,
            data: None,
        });
    let mut retried = said(&["hi", "hello"]);
    retried.versions.insert(
        0,
        crate::domain::ReplyVersions {
            others: vec![Default::default()],
            shown: 0,
        },
    );
    app.import_chats(vec![card, attached, retried]);
    assert_eq!(app.state.chats.len(), 11);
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

#[test]
fn chats_a_quit_could_not_save_are_kept_in_a_file_the_next_start_points_out() {
    // Cmd+Q on macOS quits without asking, so a failing last save lost them silently.
    let mut app = app();
    let folder = attach_store(&mut app);
    std::fs::create_dir_all(&folder).unwrap();
    let blocker = folder.join("not-a-folder");
    std::fs::write(&blocker, "a file where the data folder would be").unwrap();
    app.store = Some(Store::new(blocker.join("state.sqlite3")));
    app.state.chats[0].begin("asked just before quitting".into());
    app.state.chats[0].finish(None);
    let kept = app.save_before_quit(&folder).expect("the chats are kept");
    let database = folder.join("import.sqlite3");
    let chats = crate::storage::archive::import_into(&kept, &database)
        .unwrap()
        .chats;
    assert_eq!(chats[0].messages[0].content, "asked just before quitting");

    // The next start says where they are, once.
    let files = crate::app::persistence::unsaved_at_quit(&folder);
    assert_eq!(files.len(), 1);
    let notice = crate::app::persistence::unsaved_notice(&files).unwrap();
    assert!(notice.contains(&files[0].display().to_string()), "{notice}");
    assert!(crate::app::persistence::unsaved_at_quit(&folder).is_empty());

    // A quit that saves leaves no file, and so does one with nothing to save.
    let mut saved = self::app();
    saved.store = Some(Store::new(folder.join("state.sqlite3")));
    assert!(saved.save_before_quit(&folder).is_none());
    assert!(self::app().save_before_quit(&folder).is_none());
    assert!(crate::app::persistence::unsaved_at_quit(&folder).is_empty());
    std::fs::remove_dir_all(folder).unwrap();
}
