use super::*;
use crate::{agent::SessionTools, app::confirm::Pending, workspace::Workspace};

fn escape(app: &mut JanusApp, context: &egui::Context) {
    let _ = context.run(
        egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            ..Default::default()
        },
        |context| app.escape(context),
    );
}

/// Give the selected chat `count` finished exchanges: `question N` and `answer N`.
fn exchanges(app: &mut JanusApp, count: usize) {
    let chat = &mut app.state.chats[0];
    for i in 0..count {
        chat.begin(format!("question {i}"));
        chat.messages.last_mut().unwrap().content = format!("answer {i}");
        chat.finish(None);
    }
}

#[test]
fn deleting_a_chat_waits_for_confirmation_and_escape_cancels_it() {
    let mut app = app();
    exchanges(&mut app, 1);
    let context = egui::Context::default();
    app.request_delete(1);
    assert!(app.dialog_open());
    assert_eq!(app.state.chats[0].id, 1);
    escape(&mut app, &context);
    assert!(app.confirm.is_none());
    assert_eq!(app.state.chats[0].messages.len(), 2);

    app.request_delete(1);
    app.confirm_pending();
    assert!(app.state.chats.iter().all(|chat| chat.id != 1));
}

#[test]
fn restarting_before_later_exchanges_waits_for_confirmation() {
    let mut app = app();
    exchanges(&mut app, 3);
    app.request_restart(2, "edited".into(), true);
    match &app.confirm {
        Some(Pending::Restart {
            position, later, ..
        }) => assert_eq!((*position, *later), (2, 1)),
        _ => panic!("restart should wait for confirmation"),
    }
    // Nothing is dropped until the user confirms.
    assert_eq!(app.state.chats[0].messages.len(), 6);
    assert_eq!(app.state.chats[0].messages[2].content, "question 1");
    assert!(app.active.is_empty());
}

#[test]
fn redoing_the_latest_exchange_needs_no_confirmation() {
    let mut app = app();
    // Nothing listens here: the restarted request fails at once and is stopped below.
    app.state.settings.base_url = "http://127.0.0.1:9/v1".into();
    exchanges(&mut app, 2);
    app.request_restart(2, "question 1 again".into(), false);
    assert!(app.confirm.is_none());
    assert_eq!(app.state.chats[0].messages[2].content, "question 1 again");
    assert!(app.active.contains_key(&1));
    app.stop(1);
}

#[test]
fn escape_on_an_idle_chat_keeps_its_background_processes() {
    let mut app = app();
    let root = crate::workspace::fixture();
    app.state.chats[0].set_workspace(Some(root.clone()));
    app.tool_sessions
        .insert(1, SessionTools::new(Workspace::open(&root).unwrap()));
    let context = egui::Context::default();
    escape(&mut app, &context);
    assert!(app.tool_sessions.contains_key(&1));

    // A running request is still stopped by Escape.
    let (cancel, mut cancelled) = oneshot::channel();
    app.active.insert(1, Active::reply(1, cancel));
    escape(&mut app, &context);
    assert!(cancelled.try_recv().is_ok());
    assert!(!app.active.contains_key(&1));
}

#[test]
fn an_unreadable_database_is_set_aside_from_the_notice_and_saving_resumes() {
    let mut app = app();
    let directory = attach_store(&mut app);
    let store = app.store.take().unwrap();
    store.save(&app.state).unwrap();
    let db = rusqlite::Connection::open(&store.path).unwrap();
    db.execute_batch("PRAGMA user_version=99;").unwrap();
    drop(db);
    assert!(store.load().is_err());
    let path = store.path.clone();
    app.unreadable = Some(store);
    app.notice = Some("历史记录读取失败".into());

    // While nothing can be saved, autosave stays quiet: the notice already says so.
    app.dirty = true;
    app.last_save = Instant::now()
        .checked_sub(Duration::from_secs(2))
        .unwrap_or_else(Instant::now);
    app.autosave_state(&egui::Context::default());
    assert!(app.toast.is_none());

    app.state.chats[0].draft = "恢复后的草稿".into();
    app.state.chats[0].touch();
    app.set_aside_unreadable();
    assert!(app.notice.is_none() && app.unreadable.is_none() && app.store.is_some());
    let saved = Store::new(path).load().unwrap();
    assert_eq!(saved.chats[0].draft, "恢复后的草稿");
    assert!(std::fs::read_dir(&directory).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("unreadable-")
    }));
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn the_confirmation_dialog_names_what_will_be_lost_and_its_button_confirms() {
    let mut app = app();
    exchanges(&mut app, 1);
    app.state.chats[0].title = "季度报告".into();
    app.request_delete(1);
    let context = egui::Context::default();
    theme::apply(&context);
    let frame = |app: &mut JanusApp, events: Vec<egui::Event>| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                events,
                ..Default::default()
            },
            |context| app.confirm_window(context),
        )
    };
    // A new window measures itself on its first frame and draws from the next.
    frame(&mut app, vec![]);
    let output = frame(&mut app, vec![]);
    let texts: Vec<String> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.job.text.clone()),
            _ => None,
        })
        .collect();
    assert!(
        texts.iter().any(|text| text.contains("季度报告")),
        "{texts:?}"
    );
    let pos = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == "删除" => {
                Some(text.pos + text.galley.size() / 2.)
            }
            _ => None,
        })
        .expect("confirm button");
    let click = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(
        &mut app,
        vec![egui::Event::PointerMoved(pos), click(true), click(false)],
    );
    frame(&mut app, vec![]);
    assert!(app.state.chats.iter().all(|chat| chat.id != 1));
}
