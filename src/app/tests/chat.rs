use super::*;

#[test]
fn cancelling_an_inline_edit_preserves_history_and_sidebar_titles_are_left_aligned() {
    let mut app = app();
    app.state.chats[0].begin("original question".into());
    app.state.chats[0].messages.last_mut().unwrap().content = "original answer".into();
    app.state.chats[0].finish(None);
    app.state.chats[0].title = "Short".into();
    let original = serde_json::to_string(&app.state.chats[0]).unwrap();
    let context = egui::Context::default();
    egui_extras::install_image_loaders(&context);
    #[cfg(target_os = "macos")]
    crate::platform::macos::apply_system_fonts(&context).unwrap();
    theme::apply(&context);
    app.edit_message(0);
    chat_frame(&mut app, &context, vec![]);
    let output = chat_frame(
        &mut app,
        &context,
        vec![egui::Event::Text(" changed".into())],
    );
    assert!(
        app.editing
            .values()
            .next()
            .unwrap()
            .content
            .contains("changed")
    );
    assert_eq!(
        serde_json::to_string(&app.state.chats[0]).unwrap(),
        original
    );
    let text_position = |label| {
        output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == label => {
                Some(text.pos + text.galley.size() / 2.)
            }
            _ => None,
        })
    };
    let title = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == "Short" => Some(text.pos),
            _ => None,
        })
        .unwrap();
    assert!((title.x - 22.).abs() < 1.);
    let cancel = text_position("取消").unwrap();
    chat_frame(
        &mut app,
        &context,
        vec![
            egui::Event::PointerMoved(cancel),
            egui::Event::PointerButton {
                pos: cancel,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos: cancel,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    assert!(app.editing.is_empty());
    assert_eq!(
        serde_json::to_string(&app.state.chats[0]).unwrap(),
        original
    );
}

#[test]
fn edited_messages_use_the_preserved_context_and_ignore_the_cancelled_reply() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut bytes = Vec::new();
        let mut buffer = [0; 1024];
        let header_end = loop {
            let count = stream.read(&mut buffer).unwrap();
            assert!(count > 0 && bytes.len() < 65536);
            bytes.extend_from_slice(&buffer[..count]);
            if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
                break end + 4;
            }
        };
        let headers = std::str::from_utf8(&bytes[..header_end]).unwrap();
        assert!(headers.starts_with("POST /v1/chat/completions HTTP/1.1\r\n"));
        let length: usize = headers
            .lines()
            .find_map(|line| {
                line.split_once(':')
                    .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                    .map(|(_, value)| value.trim().parse().unwrap())
            })
            .unwrap();
        while bytes.len() < header_end + length {
            let count = stream.read(&mut buffer).unwrap();
            assert!(count > 0 && bytes.len() < 65536);
            bytes.extend_from_slice(&buffer[..count]);
        }
        let request: serde_json::Value =
            serde_json::from_slice(&bytes[header_end..header_end + length]).unwrap();
        let body = r#"{"choices":[{"message":{"content":"new reply"}}]}"#;
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        request
    });
    let mut app = app();
    let directory = attach_store(&mut app);
    app.state.settings.base_url = format!("http://{address}/v1");
    let chat = &mut app.state.chats[0];
    chat.begin("first question".into());
    chat.messages.last_mut().unwrap().content = "first answer".into();
    chat.finish(None);
    chat.begin("second question".into());
    chat.messages.last_mut().unwrap().content = "old second answer".into();
    chat.finish(None);
    chat.begin("later question".into());
    let (cancel, mut cancelled) = oneshot::channel();
    app.next_request = 9;
    app.active.insert(1, Active::reply(9, cancel));
    app.edit_message(2);
    app.restart_message(2, "edited second question");
    assert!(cancelled.try_recv().is_ok());
    assert!(app.editing.is_empty());
    assert_eq!(app.active[&1].request, 10);
    (app.emit)(Event::Delta {
        chat: 1,
        request: 9,
        text: "stale reply".into(),
    });
    (app.emit)(Event::Finished {
        chat: 1,
        request: 9,
        error: Some("stale failure".into()),
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.active.contains_key(&1) && Instant::now() < deadline {
        app.events();
        thread::sleep(Duration::from_millis(5));
    }
    assert!(app.active.is_empty());
    let request = server.join().unwrap();
    assert_eq!(request["model"], "original-model");
    let messages: Vec<Message> = serde_json::from_value(request["messages"].clone()).unwrap();
    let system = format!(
        "{}\n\nCurrent date: {}.",
        state::SYSTEM,
        crate::domain::date::today()
    );
    assert_eq!(
        messages
            .iter()
            .map(|message| message.content.as_str())
            .collect::<Vec<_>>(),
        [
            system.as_str(),
            "first question",
            "first answer",
            "edited second question"
        ]
    );
    let chat = &app.state.chats[0];
    assert_eq!(chat.messages.len(), 4);

    assert_eq!(chat.messages[3].content, "new reply");
    assert!(chat.error.is_none());
    assert_eq!(chat.draft, "保留的对话草稿");
    // The reply records the model that wrote it, and keeps it across a restart.
    let model = |chat: &crate::domain::Chat| {
        chat.traces
            .iter()
            .filter(|trace| trace.message == 3)
            .flat_map(|trace| &trace.steps)
            .find_map(|step| step.model.clone())
    };
    assert_eq!(model(chat).as_deref(), Some("original-model"));
    app.save_state().unwrap();
    let loaded = app.store.as_ref().unwrap().load().unwrap();
    assert_eq!(loaded.chats[0].messages[3].content, "new reply");
    assert_eq!(model(&loaded.chats[0]).as_deref(), Some("original-model"));
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn incomplete_configuration_preserves_the_original_messages_and_edit() {
    let mut app = app();
    app.state.chats[0].begin("original question".into());
    app.state.chats[0].messages.last_mut().unwrap().content = "original answer".into();
    app.state.chats[0].finish(None);
    app.edit_message(0);
    app.editing.values_mut().next().unwrap().content = "edited question".into();
    let original = serde_json::to_string(&app.state.chats[0]).unwrap();
    app.state.settings.base_url.clear();
    assert!(app.prepare_restart(0, "edited question").is_none());
    assert!(app.page == Page::Settings);
    assert_eq!(
        app.editing.values().next().unwrap().content,
        "edited question"
    );
    assert_eq!(
        serde_json::to_string(&app.state.chats[0]).unwrap(),
        original
    );
    app.close_preferences();
    app.state.settings.base_url = "https://api.example.com/v1".into();
    app.state.settings.model.clear();
    assert!(app.prepare_restart(0, "edited question").is_none());
    assert!(app.model_menu_requested);
    assert!(!app.editing.is_empty());
    assert_eq!(
        serde_json::to_string(&app.state.chats[0]).unwrap(),
        original
    );
}

#[test]
fn context_meter_ignores_cancelled_requests_and_tracks_the_active_chat() {
    use crate::domain::context::{ContextUsage, UsageSource};
    let mut app = app();
    let (cancel, _cancelled) = oneshot::channel();
    app.active.insert(1, Active::reply(4, cancel));
    for (request, tokens) in [(3, 999), (4, 123), (3, 999)] {
        (app.emit)(Event::ContextUsage {
            chat: 1,
            request,
            usage: ContextUsage::new(&app.state.settings, tokens, UsageSource::Reported),
        });
    }
    app.events();
    assert_eq!(
        app.state.chats[0].context_usage.as_ref().unwrap().tokens,
        123
    );
    app.active.remove(&1);
    (app.emit)(Event::ContextUsage {
        chat: 1,
        request: 4,
        usage: ContextUsage::new(&app.state.settings, 999, UsageSource::Reported),
    });
    app.events();
    assert_eq!(
        app.state.chats[0].context_usage.as_ref().unwrap().tokens,
        123
    );
    app.state.chats[0].set_workspace(Some(std::env::temp_dir()));
    assert!(app.state.chats[0].context_usage.is_none());
}

#[test]
fn a_reply_cut_off_at_the_output_limit_can_go_on_and_keeps_the_draft() {
    let mut app = app();
    // Nothing listens here: the continued request fails at once and is stopped below.
    app.state.settings.base_url = "http://127.0.0.1:9/v1".into();
    let chat = &mut app.state.chats[0];
    chat.begin("write the guide".into());
    chat.append_answer("Step one: install");
    chat.finish(Some(
        "模型输出达到长度限制（finish_reason=length），本轮未完成".into(),
    ));
    let context = egui::Context::default();
    theme::apply(&context);
    let button = |output: &egui::FullOutput, label: &str| {
        output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == label => {
                Some(text.pos + text.galley.size() / 2.)
            }
            _ => None,
        })
    };
    chat_frame(&mut app, &context, vec![]);
    let output = chat_frame(&mut app, &context, vec![]);
    let resume = button(&output, "继续").expect("a continue button");
    assert!(button(&output, "重试").is_some_and(|retry| retry.x > resume.x));
    let click = |pressed| egui::Event::PointerButton {
        pos: resume,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    chat_frame(
        &mut app,
        &context,
        vec![egui::Event::PointerMoved(resume), click(true), click(false)],
    );
    assert!(app.active.contains_key(&1));
    let chat = &app.state.chats[0];
    let contents: Vec<_> = chat.messages.iter().map(|m| m.content.as_str()).collect();
    assert_eq!(
        contents,
        ["write the guide", "Step one: install", "继续", ""]
    );
    assert_eq!(chat.draft, "保留的对话草稿");
    assert!(chat.error.is_none());
    app.stop(1);

    // Other failures only offer to retry.
    app.state.chats[0].finish(Some("连接中断".into()));
    chat_frame(&mut app, &context, vec![]);
    let output = chat_frame(&mut app, &context, vec![]);
    assert!(button(&output, "重试").is_some());
    let shown = |label: &str| {
        output
            .shapes
            .iter()
            .filter(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == label))
            .count()
    };
    assert_eq!(shown("继续"), 1, "only the message sent, no button");
}

#[test]
fn a_task_stopped_at_the_round_limit_or_by_closing_the_app_can_go_on() {
    for stopped in ["round limit", "app closed"] {
        let mut app = app();
        let chat = &mut app.state.chats[0];
        chat.begin("refactor everything".into());
        chat.append_answer("Halfway there");
        if stopped == "round limit" {
            chat.finish(Some(
                "已达到单次请求的 200 轮模型调用上限（max_rounds=200），任务未完成；点“继续”可以接着做"
                    .into(),
            ));
        } else {
            chat.start_trace(4);
            chat.update_step(
                4,
                crate::domain::execution::Step::new(
                    "model:4".into(),
                    crate::domain::execution::StepKind::Model,
                    "Model".into(),
                ),
            );
            chat.recover_after_close();
        }
        let context = egui::Context::default();
        theme::apply(&context);
        chat_frame(&mut app, &context, vec![]);
        let output = chat_frame(&mut app, &context, vec![]);
        let buttons: Vec<&str> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text)
                    if ["继续", "重试"].contains(&text.galley.job.text.as_str()) =>
                {
                    Some(text.galley.job.text.as_str())
                }
                _ => None,
            })
            .collect();
        assert_eq!(buttons, ["继续", "重试"], "{stopped}");
    }
}

#[test]
fn a_first_exchange_asks_the_service_that_answered_for_a_title_and_newer_titles_win() {
    let mut app = app();
    let (cancel, _cancelled) = oneshot::channel();
    let chat = &mut app.state.chats[0];
    chat.begin("How do I rotate logs?".into());
    chat.append_answer("Use logrotate.");
    app.state.settings.connection.base_url = "http://127.0.0.1:9/v1".into();
    let mut route = app.state.settings.clone();
    route.model = "local-model".into();
    app.active
        .insert(1, Active::reply(7, cancel).routed(route.clone()));
    // Another model picked while the reply was written never sees this chat.
    app.state.settings.chat_model = "cloud-model".into();
    (app.emit)(Event::Finished {
        chat: 1,
        request: 7,
        error: None,
    });
    app.events();
    let [
        BackgroundRequest::Title {
            settings,
            chat,
            expected,
            exchange,
        },
    ] = app.background_requests.as_slice()
    else {
        panic!("one title request");
    };
    assert_eq!((*chat, expected.as_str()), (1, "How do I rotate logs?"));
    assert_eq!(exchange.1, "Use logrotate.");
    assert_eq!(settings.model, "local-model");
    assert_eq!(settings.connection.base_url, "http://127.0.0.1:9/v1");
    let titled = |question: &str, title: &str| Event::Titled {
        chat: 1,
        expected: "How do I rotate logs?".into(),
        question: question.into(),
        title: title.into(),
    };
    (app.emit)(titled("How do I rotate logs?", "Rotating logs"));
    app.events();
    assert_eq!(app.state.chats[0].title, "Rotating logs");
    assert!(app.state.chats[0].title_generated);
    // A second suggestion for the same exchange changes nothing.
    (app.emit)(titled("How do I rotate logs?", "Log rotation"));
    app.events();
    assert_eq!(app.state.chats[0].title, "Rotating logs");

    // Editing the first message drops the suggested title for one from the new text,
    // and a suggestion still on its way for the old text is not taken.
    let chat = &mut app.state.chats[0];
    chat.restart_from(0, "Rotate logs weekly?").unwrap();
    assert_eq!(chat.title, "Rotate logs weekly?");
    assert!(!chat.title_generated);
    chat.title = "How do I rotate logs?".into();
    (app.emit)(titled("How do I rotate logs?", "Stale"));
    app.events();
    assert_eq!(app.state.chats[0].title, "How do I rotate logs?");

    // A request that kept no route asks nobody.
    let (cancel, _cancelled) = oneshot::channel();
    app.background_requests.clear();
    app.state.chats[0].title = "Rotate logs weekly?".into();
    app.active.insert(1, Active::reply(8, cancel));
    app.state.chats[0].append_answer("Use a weekly rule.");
    (app.emit)(Event::Finished {
        chat: 1,
        request: 8,
        error: None,
    });
    app.events();
    assert!(app.background_requests.is_empty());

    // The service it went to is asked while it stays as it was, but not once it was
    // turned off or given another key while the reply was written.
    for (change, asked) in [
        (
            (|_: &mut crate::domain::Settings| {}) as fn(&mut crate::domain::Settings),
            true,
        ),
        (|settings| settings.connection.enabled = false, false),
        (
            |settings| settings.connection.api_key = "a-new-key".into(),
            false,
        ),
    ] {
        let saved = app.state.settings.clone();
        change(&mut app.state.settings);
        let (cancel, _cancelled) = oneshot::channel();
        app.background_requests.clear();
        app.state.chats[0].title = "Rotate logs weekly?".into();
        app.state.chats[0].title_generated = false;
        app.active
            .insert(1, Active::reply(9, cancel).routed(route.clone()));
        (app.emit)(Event::Finished {
            chat: 1,
            request: 9,
            error: None,
        });
        app.events();
        assert_eq!(app.background_requests.len(), usize::from(asked));
        app.state.settings = saved;
    }
}

#[test]
fn what_a_reply_sent_just_before_quitting_is_kept_and_a_queued_message_waits() {
    let mut app = app();
    let chat = &mut app.state.chats[0];
    chat.begin("question".into());
    let (cancel, _cancelled) = oneshot::channel();
    app.next_request = 4;
    app.active.insert(1, Active::reply(4, cancel));
    app.state.chats[0].draft = "and then?".into();
    app.send_after.insert(1);
    (app.emit)(Event::Delta {
        chat: 1,
        request: 4,
        text: "the end of the reply".into(),
    });
    (app.emit)(Event::Finished {
        chat: 1,
        request: 4,
        error: None,
    });
    app.settle_before_quit();
    let chat = &app.state.chats[0];
    assert_eq!(
        chat.messages.last().unwrap().content,
        "the end of the reply"
    );
    assert!(app.active.is_empty(), "nothing new goes out as Janus quits");
    assert_eq!(chat.draft, "and then?");
}

#[test]
fn an_edit_in_progress_survives_being_asked_for_again_and_edits_in_other_chats() {
    let mut app = app();
    for id in [1, 2] {
        if id == 2 {
            app.state.chats.push(crate::domain::Chat::new(2));
            app.state.selected = Some(2);
        }
        let index = app.current_index().unwrap();
        app.state.chats[index].begin(format!("question {id}"));
        app.state.chats[index].messages.last_mut().unwrap().content = "answer".into();
        app.state.chats[index].finish(None);
    }
    app.state.selected = Some(1);
    app.edit_message(0);
    app.editing.get_mut(&1).unwrap().content = "question 1, reworded".into();
    app.editing.get_mut(&1).unwrap().focus = false;
    // Up again in the empty field, or Edit on the same message, comes back to it.
    app.edit_message(0);
    let edit = &app.editing[&1];
    assert_eq!(
        (edit.content.as_str(), edit.focus),
        ("question 1, reworded", true)
    );

    // Editing in another chat leaves this one's edit waiting.
    app.state.selected = Some(2);
    app.edit_message(0);
    assert_eq!(app.editing[&2].content, "question 2");
    assert_eq!(app.editing[&1].content, "question 1, reworded");
    app.focus_current_input();
    assert!(app.editing[&2].focus);

    // Another message in the same chat starts from what it says.
    app.state.selected = Some(1);
    app.edit_message(1);
    assert_eq!(app.editing[&1].content, "answer");
}
