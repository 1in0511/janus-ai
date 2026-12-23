use super::*;
use crate::{
    agent::SessionTools,
    domain::execution::{Step, StepKind, StepStatus},
    inference::tests::support::service,
    workspace::Workspace,
};

fn running(app: &mut JanusApp) -> oneshot::Receiver<()> {
    app.state.chats[0].begin("Original instruction".into());
    app.state.chats[0].append_answer("Partial answer");
    app.state.chats[0].start_trace(9);
    app.state.chats[0].update_step(
        9,
        Step::new("old-model".into(), StepKind::Model, "Model".into()),
    );
    let (cancel, cancelled) = oneshot::channel();
    app.next_request = 9;
    app.active.insert(1, Active::reply(9, cancel));
    cancelled
}

#[test]
fn sending_during_generation_cancels_the_old_reply_and_immediately_submits_the_draft() {
    for click_button in [false, true] {
        let (settings, server) = service(
            "200 OK",
            r#"{"choices":[{"message":{"content":"Replacement answer"},"finish_reason":"stop"}]}"#,
            1,
        );
        let mut app = app();
        app.state.settings.base_url = settings.base_url.clone();
        let root = crate::workspace::fixture();
        app.state.chats[0].workspace = Some(root.clone());
        let old_tools = SessionTools::new(Workspace::open(&root).unwrap());
        app.tool_sessions.insert(1, old_tools.clone());
        let mut cancelled = running(&mut app);
        app.state.chats[0].draft = "Replacement instruction".into();
        app.focus_input = true;
        let context = egui::Context::default();
        context.enable_accesskit();
        theme::apply(&context);
        egui_extras::install_image_loaders(&context);
        chat_frame(&mut app, &context, vec![]);
        let output = chat_frame(&mut app, &context, vec![]);
        let events = if click_button {
            click_named(&output, "打断并发送")
        } else {
            vec![press(egui::Key::Enter)]
        };
        chat_frame(&mut app, &context, events);
        assert!(cancelled.try_recv().is_ok());
        assert_eq!(app.active[&1].request, 10);
        // The tool session stays, so processes earlier requests started keep running.
        assert_eq!(app.tool_sessions[&1].id(), old_tools.id());
        assert!(app.state.chats[0].draft.is_empty());
        assert_eq!(app.state.chats[0].messages[1].content, "Partial answer");
        assert_eq!(
            app.state.chats[0].messages[2].content,
            "Replacement instruction"
        );
        assert_eq!(
            app.state.chats[0].traces[0].steps[0].status,
            StepStatus::Stopped
        );
        (app.emit)(Event::Delta {
            chat: 1,
            request: 9,
            text: "Stale answer".into(),
        });
        (app.emit)(Event::Finished {
            chat: 1,
            request: 9,
            error: Some("Stale error".into()),
        });
        let requests = server.join().unwrap();
        let body: serde_json::Value =
            serde_json::from_str(requests[0].split_once("\r\n\r\n").unwrap().1).unwrap();
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(
            messages.last().unwrap()["content"],
            "Replacement instruction"
        );
        // What the interrupted reply said stays, and the model is told it was stopped.
        assert!(
            messages.iter().any(|message| message["role"] == "assistant"
                && message["content"]
                    == "Partial answer\n\n[The user stopped this reply before it finished.]"),
            "{body}"
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.active.contains_key(&1) && Instant::now() < deadline {
            app.events();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.active.is_empty());
        assert_eq!(app.state.chats[0].messages[3].content, "Replacement answer");
        assert!(app.state.chats[0].error.is_none());
        app.stop(1);
        std::fs::remove_dir_all(root).unwrap();
    }
}

/// A click in the middle of the control whose accessible name is `label`.
fn click_named(output: &egui::FullOutput, label: &str) -> Vec<egui::Event> {
    let bounds = output
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find_map(|(_, node)| {
            (node.label() == Some(label))
                .then(|| node.bounds())
                .flatten()
        })
        .unwrap_or_else(|| panic!("no control named {label}"));
    let pos = egui::pos2(
        ((bounds.x0 + bounds.x1) / 2.) as f32,
        ((bounds.y0 + bounds.y1) / 2.) as f32,
    );
    vec![
        egui::Event::PointerMoved(pos),
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        },
    ]
}

fn press(key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

const QUEUE: &str = "回复结束后自动发送这条消息（Tab），不打断正在进行的回复；再点一次取消";

#[test]
fn a_message_can_wait_for_the_reply_and_goes_out_when_it_finishes() {
    let (settings, server) = service(
        "200 OK",
        r#"{"choices":[{"message":{"content":"Second answer"},"finish_reason":"stop"}]}"#,
        1,
    );
    let mut app = app();
    app.state.settings.base_url = settings.base_url.clone();
    let mut cancelled = running(&mut app);
    app.state.chats[0].draft = "Next instruction".into();
    app.focus_input = true;
    let context = egui::Context::default();
    context.enable_accesskit();
    theme::apply(&context);
    chat_frame(&mut app, &context, vec![]);
    chat_frame(&mut app, &context, vec![]);
    chat_frame(&mut app, &context, vec![press(egui::Key::Tab)]);
    // The reply goes on; the message waits in the field.
    assert!(app.send_after.contains(&1));
    assert!(matches!(
        cancelled.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    assert_eq!(app.active[&1].request, 9);
    assert_eq!(app.state.chats[0].draft, "Next instruction");
    // It can still change before it goes, and goes while another chat is in view.
    app.state.chats[0].draft.push_str(", in Rust");
    app.state.chats.push(Chat::new(2));
    app.state.selected = Some(2);
    app.focus_input = false;
    // An earlier message being edited stays open when it goes.
    app.editing.insert(
        1,
        crate::ui::components::message_editor::MessageEdit {
            chat: 1,
            position: 0,
            content: "Original, reworded".into(),
            focus: false,
        },
    );
    (app.emit)(Event::Delta {
        chat: 1,
        request: 9,
        text: " and done".into(),
    });
    (app.emit)(Event::Finished {
        chat: 1,
        request: 9,
        error: None,
    });
    app.events();
    assert!(app.send_after.is_empty());
    assert_eq!(app.active[&1].request, 10);
    assert_eq!(
        app.editing
            .values()
            .next()
            .map(|edit| edit.content.as_str()),
        Some("Original, reworded")
    );
    assert!(
        !app.focus_input,
        "the chat in view keeps the cursor where it was"
    );
    assert!(app.state.chats[0].draft.is_empty());
    let messages: Vec<&str> = app.state.chats[0]
        .messages
        .iter()
        .map(|message| message.content.as_str())
        .collect();
    assert_eq!(
        messages[..3],
        [
            "Original instruction",
            "Partial answer and done",
            "Next instruction, in Rust"
        ]
    );
    let requests = server.join().unwrap();
    let body: serde_json::Value =
        serde_json::from_str(requests[0].split_once("\r\n\r\n").unwrap().1).unwrap();
    let sent = body["messages"].as_array().unwrap();
    assert_eq!(sent.last().unwrap()["content"], "Next instruction, in Rust");
    assert!(
        sent.iter()
            .any(|message| message["content"] == "Partial answer and done"),
        "{body}"
    );
    app.stop(1);
}

#[test]
fn a_waiting_message_holds_while_a_restart_is_asked_about_and_goes_after_it() {
    let (settings, server) = service(
        "200 OK",
        r#"{"choices":[{"message":{"content":"Again"},"finish_reason":"stop"}]}"#,
        1,
    );
    let mut app = app();
    app.state.settings.base_url = settings.base_url.clone();
    app.state.chats[0].begin("First question".into());
    app.state.chats[0].append_answer("First answer");
    running(&mut app);
    app.state.chats[0].draft = "Third question".into();
    app.send_after.insert(1);
    // Editing the first question deletes the turn after it, so the user is asked.
    app.request_restart(0, "First question, reworded".into(), true, None);
    assert!(app.confirm.is_some());
    (app.emit)(Event::Finished {
        chat: 1,
        request: 9,
        error: None,
    });
    app.events();
    // The message waits for the answer rather than becoming a turn the dialog did not
    // count and deleting it with the rest.
    assert_eq!(app.state.chats[0].messages.len(), 4);
    assert!(app.send_after.contains(&1));
    assert_eq!(app.state.chats[0].draft, "Third question");
    app.confirm_pending();
    assert_eq!(
        app.state.chats[0].messages[0].content,
        "First question, reworded"
    );
    // Restarting takes it out of the queue, as any restart does; it stays in the field.
    assert!(app.active.contains_key(&1));
    assert_eq!(app.state.chats[0].messages.len(), 2);
    assert_eq!(app.state.chats[0].draft, "Third question");
    server.join().unwrap();
    app.stop(1);
}

#[test]
fn a_waiting_message_held_by_a_dialog_goes_when_the_dialog_is_closed() {
    let (settings, server) = service(
        "200 OK",
        r#"{"choices":[{"message":{"content":"Done"},"finish_reason":"stop"}]}"#,
        1,
    );
    let mut app = app();
    app.state.settings.base_url = settings.base_url.clone();
    app.state.chats[0].begin("First question".into());
    app.state.chats[0].append_answer("First answer");
    running(&mut app);
    app.state.chats[0].draft = "Third question".into();
    app.send_after.insert(1);
    app.request_restart(0, "First question, reworded".into(), true, None);
    (app.emit)(Event::Finished {
        chat: 1,
        request: 9,
        error: None,
    });
    app.events();
    assert_eq!(app.state.chats[0].messages.len(), 4);
    app.dismiss_confirm();
    assert_eq!(app.active[&1].request, 10);
    assert_eq!(app.state.chats[0].messages[4].content, "Third question");
    assert!(app.state.chats[0].draft.is_empty());
    server.join().unwrap();
    app.stop(1);
}

#[test]
fn a_waiting_message_sent_in_the_chat_in_view_leaves_the_cursor_where_it_is() {
    let (settings, server) = service(
        "200 OK",
        r#"{"choices":[{"message":{"content":"Done"},"finish_reason":"stop"}]}"#,
        1,
    );
    let mut app = app();
    app.state.settings.base_url = settings.base_url.clone();
    running(&mut app);
    app.state.chats[0].draft = "Next instruction".into();
    app.send_after.insert(1);
    // The user is typing somewhere else, such as an earlier message being edited.
    app.focus_input = false;
    (app.emit)(Event::Finished {
        chat: 1,
        request: 9,
        error: None,
    });
    app.events();
    assert_eq!(app.active[&1].request, 10);
    assert!(!app.focus_input);
    server.join().unwrap();
    app.stop(1);
}

#[test]
fn a_waiting_message_with_no_model_to_go_to_is_only_reported_while_settings_are_open() {
    let mut app = app();
    running(&mut app);
    app.state.chats[0].draft = "Next instruction".into();
    app.send_after.insert(1);
    // The service's models were wiped by a change in Settings, which is open.
    app.state.settings.model.clear();
    app.state.settings.chat_model.clear();
    app.page = Page::Settings;
    (app.emit)(Event::Finished {
        chat: 1,
        request: 9,
        error: None,
    });
    app.events();
    // No model menu is asked for behind Settings, which redrew the window at full
    // speed for as long as they stayed open.
    assert!(!app.model_menu_requested);
    assert!(app.toast.as_ref().is_some_and(|toast| toast.error));
    assert_eq!(app.state.chats[0].draft, "Next instruction");
}

#[test]
fn a_waiting_message_goes_once_the_attachments_added_meanwhile_are_in() {
    let (settings, server) = service(
        "200 OK",
        r#"{"choices":[{"message":{"content":"Done"},"finish_reason":"stop"}]}"#,
        1,
    );
    let mut app = app();
    app.state.settings.base_url = settings.base_url.clone();
    running(&mut app);
    app.state.chats[0].draft = "Summarize the report".into();
    app.send_after.insert(1);
    app.attachments_loading.insert(1);
    (app.emit)(Event::Finished {
        chat: 1,
        request: 9,
        error: None,
    });
    app.events();
    assert!(!app.active.contains_key(&1));
    assert!(app.send_after.contains(&1));
    app.attachments_added(1, 0, Ok(Vec::new()), Vec::new(), Vec::new());
    assert!(app.send_after.is_empty());
    assert_eq!(app.active[&1].request, 10);
    assert_eq!(
        app.state.chats[0].messages.last().unwrap().role,
        Role::Assistant
    );
    server.join().unwrap();
    app.stop(1);
}

#[test]
fn a_waiting_message_stays_in_the_field_when_the_reply_fails_stops_or_is_taken_back() {
    let context = egui::Context::default();
    context.enable_accesskit();
    theme::apply(&context);
    for end in ["fail", "stop", "click again", "clear"] {
        let mut app = app();
        running(&mut app);
        app.state.chats[0].draft = "Next instruction".into();
        chat_frame(&mut app, &context, vec![]);
        let output = chat_frame(&mut app, &context, vec![]);
        chat_frame(&mut app, &context, click_named(&output, QUEUE));
        assert!(app.send_after.contains(&1), "{end}");
        match end {
            "fail" => {
                (app.emit)(Event::Finished {
                    chat: 1,
                    request: 9,
                    error: Some("timed out".into()),
                });
                app.events();
            }
            // The Stop button stays beside a message in the field.
            "stop" => {
                let output = chat_frame(&mut app, &context, vec![]);
                chat_frame(&mut app, &context, click_named(&output, "停止生成"));
                assert!(!app.active.contains_key(&1));
            }
            "click again" => {
                let output = chat_frame(&mut app, &context, vec![]);
                chat_frame(&mut app, &context, click_named(&output, "回复后发送"));
            }
            _ => {
                // Typed over, then deleted: nothing is left to send.
                app.state.chats[0].draft = "x".into();
                chat_frame(&mut app, &context, vec![]);
                chat_frame(
                    &mut app,
                    &context,
                    vec![press(egui::Key::End), press(egui::Key::Backspace)],
                );
                assert!(app.state.chats[0].draft.is_empty());
            }
        }
        assert!(app.send_after.is_empty(), "{end}");
        let sending = app.active.get(&1).is_some_and(|job| job.request != 9);
        assert!(!sending, "{end}");
        if end != "clear" {
            assert_eq!(app.state.chats[0].draft, "Next instruction", "{end}");
        }
        app.stop(1);
    }
}

#[test]
fn blank_or_invalid_submissions_do_not_interrupt_an_active_reply() {
    let mut app = app();
    let mut cancelled = running(&mut app);
    let original = serde_json::to_string(&app.state.chats[0]).unwrap();
    app.start(" \n ".into());
    app.state.settings.model.clear();
    app.start("New instruction".into());
    assert!(app.model_menu_requested);
    assert!(matches!(
        cancelled.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    assert_eq!(app.active[&1].request, 9);
    assert_eq!(
        serde_json::to_string(&app.state.chats[0]).unwrap(),
        original
    );
    app.stop(1);
}

/// Sends `draft` in a chat without a workspace whose tools reach the web through
/// `service`'s fixture server, and waits until the reply is in.
fn send_with_links(settings: &crate::domain::settings::Settings, draft: &str) -> JanusApp {
    send_in(app(), settings, draft)
}

/// Sends `draft` in the first chat of `app`, as `send_with_links` does.
fn send_in(
    mut app: JanusApp,
    settings: &crate::domain::settings::Settings,
    draft: &str,
) -> JanusApp {
    use crate::domain::settings::{NetworkSettings, ProxyMode, ProxyScope};
    let earlier = app.state.chats[0].messages.len();
    app.state.settings.base_url = settings.base_url.clone();
    app.state.settings.preferences = settings.preferences;
    app.state.settings.network = NetworkSettings {
        mode: ProxyMode::Custom,
        scope: ProxyScope::Tools,
        proxy_url: settings.base_url.trim_end_matches("/v1").into(),
        offline_commands: false,
        commands_without_wsl: false,
        ca_certificates: String::new(),
    };
    app.state.chats[0].draft = draft.into();
    app.start(draft.into());
    assert!(app.links_reading.contains_key(&1));
    assert_eq!(app.state.chats[0].messages.len(), earlier);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while (app.links_reading.contains_key(&1) || !app.active.is_empty())
        && std::time::Instant::now() < deadline
    {
        app.events();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(app.active.is_empty() && app.links_reading.is_empty());
    app
}

#[test]
fn a_link_in_a_chat_without_a_workspace_is_read_and_goes_with_the_message() {
    let page = "<html><head><title>Release notes</title></head>\
        <body><nav>Home</nav><main><p>Cargo learned a new trick.</p></main></body></html>";
    let reply = r#"{"choices":[{"message":{"content":"Summarised"},"finish_reason":"stop"}]}"#;
    let (settings, server) = crate::inference::tests::support::scripted_service(vec![
        ("200 OK", "text/html; charset=utf-8", page),
        ("200 OK", "application/json", reply),
    ]);
    let app = send_with_links(&settings, "总结一下 http://example.com/notes。");
    let requests = server.join().unwrap();
    assert!(
        requests[0].starts_with("GET http://example.com/notes "),
        "{}",
        requests[0]
    );
    assert!(
        requests[1].contains("Cargo learned a new trick"),
        "{}",
        requests[1]
    );
    assert!(requests[1].contains("Source: http://example.com/notes"));
    let chat = &app.state.chats[0];
    assert_eq!(
        chat.messages[0].content,
        "总结一下 http://example.com/notes。"
    );
    let names: Vec<_> = chat.messages[0]
        .attachments
        .iter()
        .map(|a| a.name.as_str())
        .collect();
    assert_eq!(names, ["Release notes.md"]);
    assert!(chat.draft.is_empty() && chat.draft_attachments.is_empty());
    assert!(app.links_read.is_empty() && app.attachments_loading.is_empty());
    assert!(app.toast.is_none());
}

#[test]
fn a_link_that_cannot_be_read_does_not_hold_the_message_back() {
    let reply = r#"{"choices":[{"message":{"content":"Answered"},"finish_reason":"stop"}]}"#;
    let titled = |title: &str| {
        let text = "Enable JavaScript and cookies to continue. ".repeat(20);
        format!("<html><head><title>{title}</title></head><body><p>{text}</p></body></html>")
    };
    let (short, long) = (titled("Just a moment..."), titled(&"访问被拦截".repeat(60)));
    // The notice ends with what the site said: which tool to try instead is for a model.
    for (status, kind, page, said) in [
        ("404 Not Found", "text/plain", "gone", "HTTP 404 Not Found"),
        (
            "403 Forbidden",
            "text/html",
            &short,
            "HTTP 403 Forbidden: Just a moment...",
        ),
        ("401 Unauthorized", "text/html; charset=utf-8", &long, "…"),
    ] {
        let (settings, server) = crate::inference::tests::support::scripted_service(vec![
            (status, kind, page),
            ("200 OK", "application/json", reply),
        ]);
        let app = send_with_links(&settings, "What was at http://example.com/old ?");
        let requests = server.join().unwrap();
        assert!(!requests[1].contains("Source:"));
        let chat = &app.state.chats[0];
        assert!(chat.messages[0].attachments.is_empty());
        assert_eq!(chat.messages[1].content, "Answered");
        let toast = app.toast.as_ref().expect("the unread link is mentioned");
        let message = &toast.message;
        assert!(
            message.contains(&format!("example.com: HTTP {status}")),
            "{message}"
        );
        assert!(!toast.error && message.ends_with(said), "{message}");
        assert!(message.chars().count() < 200, "{message}");
    }
}

#[test]
fn links_are_not_read_with_a_workspace_or_with_the_preference_off() {
    for workspace in [true, false] {
        let (settings, _server) = service(
            "200 OK",
            r#"{"choices":[{"message":{"content":"Direct"},"finish_reason":"stop"}]}"#,
            1,
        );
        let mut app = app();
        app.state.settings.base_url = settings.base_url.clone();
        if workspace {
            app.state.chats[0].workspace = Some(crate::workspace::fixture());
        } else {
            app.state.settings.preferences.read_links = false;
        }
        app.state.chats[0].draft = "see https://example.com/x".into();
        app.start("see https://example.com/x".into());
        assert!(app.links_reading.is_empty() && app.attachments_loading.is_empty());
        assert_eq!(
            app.state.chats[0].messages[0].content,
            "see https://example.com/x"
        );
        app.stop(1);
    }
}

/// The tests that point web search at a fixture server take turns: the address is one
/// for the whole process.
static SEARCH_ENDPOINT: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn a_follow_up_is_searched_for_with_a_query_the_model_writes_from_the_chat() {
    let _turn = SEARCH_ENDPOINT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let query = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"**Query:** \\u201cegui Wayland support\\u201d\"},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let results = r#"<div class="result"><h2 class="result__title"><a rel="nofollow" class="result__a"
        href="//duckduckgo.com/l/?uddg=http%3A%2F%2Fexample.com%2Fwayland&amp;rut=x">Wayland in egui</a></h2></div>"#;
    let page = "<html><head><title>Wayland in egui</title></head><body><main><p>eframe runs on Wayland through winit.</p></main></body></html>";
    let reply =
        r#"{"choices":[{"message":{"content":"Yes, through winit."},"finish_reason":"stop"}]}"#;
    let (settings, server) = crate::inference::tests::support::scripted_service(vec![
        ("200 OK", "text/event-stream", query),
        ("200 OK", "text/html; charset=utf-8", results),
        ("200 OK", "text/html; charset=utf-8", page),
        ("200 OK", "application/json", reply),
    ]);
    let endpoint = settings.base_url.replace("/v1", "/html/");
    *crate::workspace::tools::web_search_endpoint()
        .lock()
        .unwrap() = Some(endpoint);
    let mut settings = settings;
    settings.preferences.search_web = true;
    let mut app = app();
    app.state.chats[0].messages = vec![
        Message::text(Role::User, "What is egui?"),
        Message::text(Role::Assistant, "A GUI library for Rust."),
    ];
    let app = send_in(app, &settings, "does it support Wayland?");
    *crate::workspace::tools::web_search_endpoint()
        .lock()
        .unwrap() = None;
    let requests = server.join().unwrap();
    assert!(requests[0].contains("Turn the user's latest message into one web search query"));
    assert!(requests[0].contains("User: What is egui?"));
    assert!(requests[0].contains("Assistant: A GUI library for Rust."));
    assert!(requests[0].contains("does it support Wayland?"));
    assert!(
        requests[1].starts_with("GET /html/?q=egui+Wayland+support "),
        "{}",
        requests[1]
    );
    assert!(requests[3].contains("# Web search: egui Wayland support"));
    assert!(requests[3].contains("eframe runs on Wayland through winit."));
    let chat = &app.state.chats[0];
    assert_eq!(chat.messages[2].content, "does it support Wayland?");
    let names: Vec<_> = chat.messages[2]
        .attachments
        .iter()
        .map(|a| a.name.as_str())
        .collect();
    assert_eq!(names, ["搜索 egui Wayland support.md"]);
    assert_eq!(chat.messages[3].content, "Yes, through winit.");
}

#[test]
fn with_web_search_on_a_message_goes_with_the_results_and_the_top_page() {
    let _turn = SEARCH_ENDPOINT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let results = r#"<div class="result"><h2 class="result__title"><a rel="nofollow" class="result__a"
        href="//duckduckgo.com/l/?uddg=http%3A%2F%2Fexample.com%2Fnews&amp;rut=x">Egui news</a></h2>
        <a class="result__snippet" href="//duckduckgo.com/l/?uddg=http%3A%2F%2Fexample.com%2Fnews">Version 0.40 is out.</a></div>"#;
    let page = "<html><head><title>Egui news</title></head><body><main><p>Version 0.40 adds a new layout engine.</p></main></body></html>";
    let reply = r#"{"choices":[{"message":{"content":"It adds a layout engine."},"finish_reason":"stop"}]}"#;
    let (settings, server) = crate::inference::tests::support::scripted_service(vec![
        ("200 OK", "text/html; charset=utf-8", results),
        ("200 OK", "text/html; charset=utf-8", page),
        ("200 OK", "application/json", reply),
    ]);
    let endpoint = settings.base_url.replace("/v1", "/html/");
    *crate::workspace::tools::web_search_endpoint()
        .lock()
        .unwrap() = Some(endpoint);
    let mut settings = settings;
    settings.preferences.search_web = true;
    let app = send_with_links(&settings, "what is new in egui?");
    *crate::workspace::tools::web_search_endpoint()
        .lock()
        .unwrap() = None;
    let requests = server.join().unwrap();
    assert!(
        requests[0].starts_with("GET /html/?q=what+is+new+in+egui%3F "),
        "{}",
        requests[0]
    );
    assert!(
        requests[1].starts_with("GET http://example.com/news "),
        "{}",
        requests[1]
    );
    let sent = &requests[2];
    assert!(
        sent.contains("# Web search: what is new in egui?"),
        "{sent}"
    );
    assert!(sent.contains("1. Egui news — http://example.com/news"));
    assert!(sent.contains("Version 0.40 is out."));
    assert!(sent.contains("Version 0.40 adds a new layout engine."));
    let chat = &app.state.chats[0];
    let names: Vec<_> = chat.messages[0]
        .attachments
        .iter()
        .map(|a| a.name.as_str())
        .collect();
    assert_eq!(names, ["搜索 what is new in egui.md"]);
    assert!(app.toast.is_none());
}

#[test]
fn the_web_search_button_shows_without_a_workspace_and_turns_search_on_and_off() {
    let mut app = app();
    let context = egui::Context::default();
    context.enable_accesskit();
    theme::apply(&context);
    egui_extras::install_image_loaders(&context);
    let label = "联网搜索：发送前先搜索网页，把搜索结果和排名靠前的网页随消息发给模型";
    let find = |output: &egui::FullOutput| {
        output
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .find_map(|(_, node)| {
                (node.label().is_some_and(|l| l == label || l == "联网搜索"))
                    .then(|| node.bounds())
                    .flatten()
            })
    };
    chat_frame(&mut app, &context, vec![]);
    let output = chat_frame(&mut app, &context, vec![]);
    let bounds = find(&output).expect("the button in a chat without a workspace");
    let pos = egui::pos2(
        ((bounds.x0 + bounds.x1) / 2.) as f32,
        ((bounds.y0 + bounds.y1) / 2.) as f32,
    );
    let press = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    chat_frame(
        &mut app,
        &context,
        vec![egui::Event::PointerMoved(pos), press(true), press(false)],
    );
    assert!(app.state.settings.preferences.search_web);
    assert!(app.settings_draft.preferences.search_web && app.dirty);
    app.state.chats[0].workspace = Some(crate::workspace::fixture());
    chat_frame(&mut app, &context, vec![]);
    let output = chat_frame(&mut app, &context, vec![]);
    assert!(
        find(&output).is_none(),
        "workspace chats search with a tool instead"
    );
}

#[test]
fn the_read_only_button_shows_in_workspace_chats_and_turns_read_only_on_and_off() {
    let mut app = app();
    app.state.chats[0].workspace = Some(crate::workspace::fixture());
    let context = egui::Context::default();
    context.enable_accesskit();
    theme::apply(&context);
    egui_extras::install_image_loaders(&context);
    let label = "只读：模型只能读取、搜索文件和网页，不能修改文件、运行命令或使用 MCP 工具";
    let find = |output: &egui::FullOutput| {
        output
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .find_map(|(_, node)| {
                (node.label().is_some_and(|l| l == label || l == "只读"))
                    .then(|| node.bounds())
                    .flatten()
            })
    };
    let click = |app: &mut JanusApp| {
        chat_frame(app, &context, vec![]);
        let output = chat_frame(app, &context, vec![]);
        let bounds = find(&output).expect("the button in a workspace chat");
        let pos = egui::pos2(
            ((bounds.x0 + bounds.x1) / 2.) as f32,
            ((bounds.y0 + bounds.y1) / 2.) as f32,
        );
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        chat_frame(
            app,
            &context,
            vec![egui::Event::PointerMoved(pos), press(true), press(false)],
        );
    };
    click(&mut app);
    assert!(app.state.settings.preferences.read_only);
    assert!(app.settings_draft.preferences.read_only && app.dirty);
    click(&mut app);
    assert!(!app.state.settings.preferences.read_only);
    app.state.chats[0].workspace = None;
    chat_frame(&mut app, &context, vec![]);
    let output = chat_frame(&mut app, &context, vec![]);
    assert!(
        find(&output).is_none(),
        "chats without a workspace change nothing"
    );
}

#[test]
fn pages_read_for_a_message_wait_for_a_reply_started_meanwhile() {
    let mut app = app();
    app.state.chats[0].draft = "what does https://example.com/a say?".into();
    app.links_reading.insert(
        1,
        (
            "what does https://example.com/a say?".into(),
            vec!["https://example.com/a".into()],
        ),
    );
    app.attachments_loading.insert(1);
    // Regenerated while the page was read.
    let mut cancelled = running(&mut app);
    app.links_read(
        1,
        vec!["https://example.com/a".into()],
        Vec::new(),
        Vec::new(),
    );
    assert!(matches!(
        cancelled.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    assert_eq!(app.active[&1].request, 9);
    assert!(app.send_after.contains(&1), "it goes when the reply ends");
}

#[test]
fn files_dropped_while_pages_are_read_are_added_after() {
    let mut app = app();
    let directory = attach_store(&mut app);
    std::fs::create_dir_all(&directory).unwrap();
    let note = directory.join("note.txt");
    std::fs::write(&note, "hello").unwrap();
    app.links_reading
        .insert(1, ("an earlier draft".into(), Vec::new()));
    app.attachments_loading.insert(1);
    let context = egui::Context::default();
    let _ = context.run(
        egui::RawInput {
            dropped_files: vec![egui::DroppedFile {
                path: Some(note),
                ..Default::default()
            }],
            ..Default::default()
        },
        |context| app.dropped_attachments(context),
    );
    assert!(app.state.chats[0].draft_attachments.is_empty());
    app.links_read(1, Vec::new(), Vec::new(), Vec::new());
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while app.state.chats[0].draft_attachments.is_empty() && std::time::Instant::now() < until {
        app.events();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(app.state.chats[0].draft_attachments[0].name, "note.txt");
    assert!(app.waiting_inputs.is_empty());
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn files_dropped_together_are_added_but_the_one_that_cannot_be_is_named() {
    let mut app = app();
    let directory = attach_store(&mut app);
    std::fs::create_dir_all(&directory).unwrap();
    let note = directory.join("note.txt");
    std::fs::write(&note, "hello").unwrap();
    let animation = directory.join("anim.gif");
    std::fs::write(
        &animation,
        b"GIF89a\x01\x00\x01\x00\x80\x00\x00\xff\xff\xff\x00\x00\x00;",
    )
    .unwrap();
    let context = egui::Context::default();
    let drop = |app: &mut JanusApp, paths: &[&std::path::Path]| {
        app.toast = None;
        let dropped_files = paths
            .iter()
            .map(|path| egui::DroppedFile {
                path: Some(path.to_path_buf()),
                ..Default::default()
            })
            .collect();
        let _ = context.run(
            egui::RawInput {
                dropped_files,
                ..Default::default()
            },
            |context| app.dropped_attachments(context),
        );
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while app.attachments_loading.contains(&1) && std::time::Instant::now() < until {
            app.events();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        app.toast
            .take()
            .map(|toast| toast.message)
            .unwrap_or_default()
    };
    let why = drop(&mut app, &[&note, &animation]);
    let names: Vec<_> = app.state.chats[0]
        .draft_attachments
        .iter()
        .map(|attachment| attachment.name.as_str())
        .collect();
    assert_eq!(names, ["note.txt"]);
    assert!(why.starts_with("anim.gif："), "{why}");

    // Alone, it is still named, and nothing is added.
    app.state.chats[0].draft_attachments.clear();
    let why = drop(&mut app, &[&animation]);
    assert!(app.state.chats[0].draft_attachments.is_empty());
    assert!(why.starts_with("anim.gif："), "{why}");
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn a_chat_brought_back_after_deleting_it_has_its_edit_and_the_files_being_read() {
    let mut app = app();
    let directory = attach_store(&mut app);
    std::fs::create_dir_all(&directory).unwrap();
    let note = directory.join("note.txt");
    std::fs::write(&note, "hello").unwrap();
    app.state.chats[0].begin("question".into());
    app.state.chats[0].messages.last_mut().unwrap().content = "answer".into();
    app.state.chats[0].finish(None);
    let context = egui::Context::default();
    let drop = |app: &mut JanusApp| {
        app.state.selected = Some(1);
        let _ = context.run(
            egui::RawInput {
                dropped_files: vec![egui::DroppedFile {
                    path: Some(note.clone()),
                    ..Default::default()
                }],
                ..Default::default()
            },
            |context| app.dropped_attachments(context),
        );
        assert!(app.attachments_loading.contains(&1));
    };
    let wait = |app: &mut JanusApp, done: &dyn Fn(&JanusApp) -> bool| {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !done(app) && std::time::Instant::now() < until {
            app.events();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    let names = |app: &JanusApp| -> Vec<String> {
        app.state.chats[0]
            .draft_attachments
            .iter()
            .map(|attachment| attachment.name.clone())
            .collect()
    };
    app.edit_message(0);
    app.editing.get_mut(&1).unwrap().content = "question, reworded".into();

    // Brought back before the file is read: the message waits for it again.
    drop(&mut app);
    app.delete_chat(1);
    app.undo_delete();
    assert_eq!(app.editing[&1].content, "question, reworded");
    assert!(app.attachments_loading.contains(&1));
    wait(&mut app, &|app| !app.attachments_loading.contains(&1));
    assert_eq!(names(&app), ["note.txt"]);

    // Read while the chat is deleted, the file joins its draft there.
    app.state.chats[0].draft_attachments.clear();
    drop(&mut app);
    app.delete_chat(1);
    wait(&mut app, &|app| {
        app.deleted
            .as_ref()
            .is_some_and(|deleted| deleted.kept[&1].load.is_none())
    });
    app.undo_delete();
    assert!(!app.attachments_loading.contains(&1));
    assert_eq!(names(&app), ["note.txt"]);
    assert_eq!(app.editing[&1].content, "question, reworded");
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn interrupting_a_reply_with_a_message_that_links_a_page_stops_the_reply_first() {
    let page = "<html><head><title>Release notes</title></head>\
        <body><main><p>Cargo learned a new trick.</p></main></body></html>";
    let reply = r#"{"choices":[{"message":{"content":"Summarised"},"finish_reason":"stop"}]}"#;
    let (settings, server) = crate::inference::tests::support::scripted_service(vec![
        ("200 OK", "text/html; charset=utf-8", page),
        ("200 OK", "application/json", reply),
    ]);
    let mut app = app();
    let mut cancelled = running(&mut app);
    let app = send_in(app, &settings, "总结一下 http://example.com/notes。");
    server.join().unwrap();
    assert_eq!(cancelled.try_recv(), Ok(()), "the old reply is stopped");
    let chat = &app.state.chats[0];
    let sent = &chat.messages[chat.messages.len() - 2];
    assert_eq!(sent.content, "总结一下 http://example.com/notes。");
    assert_eq!(sent.attachments[0].name, "Release notes.md");
    assert_eq!(chat.messages.last().unwrap().content, "Summarised");
}

#[test]
fn files_dropped_while_pages_are_read_go_with_the_message_waiting_for_them() {
    let (settings, _server) = service(
        "200 OK",
        r#"{"choices":[{"message":{"content":"Read both"},"finish_reason":"stop"}]}"#,
        1,
    );
    let mut app = app();
    app.state.settings.base_url = settings.base_url.clone();
    let directory = attach_store(&mut app);
    std::fs::create_dir_all(&directory).unwrap();
    let note = directory.join("note.txt");
    std::fs::write(&note, "hello").unwrap();
    let draft = "what does https://example.com/a say?";
    app.state.chats[0].draft = draft.into();
    app.links_reading
        .insert(1, (draft.into(), vec!["https://example.com/a".into()]));
    app.attachments_loading.insert(1);
    let context = egui::Context::default();
    let _ = context.run(
        egui::RawInput {
            dropped_files: vec![egui::DroppedFile {
                path: Some(note),
                ..Default::default()
            }],
            ..Default::default()
        },
        |context| app.dropped_attachments(context),
    );
    app.links_read(
        1,
        vec!["https://example.com/a".into()],
        Vec::new(),
        Vec::new(),
    );
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while (app.state.chats[0].messages.len() < 2 || !app.active.is_empty())
        && std::time::Instant::now() < until
    {
        app.events();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let chat = &app.state.chats[0];
    assert_eq!(chat.messages[0].content, draft);
    let names: Vec<_> = chat.messages[0]
        .attachments
        .iter()
        .map(|a| a.name.as_str())
        .collect();
    assert_eq!(names, ["note.txt"]);
    assert!(chat.draft_attachments.is_empty() && app.waiting_inputs.is_empty());
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn deleting_a_chat_forgets_the_files_and_pages_waiting_for_it() {
    let mut app = app();
    app.attachments_loading.insert(1);
    app.links_reading.insert(
        1,
        (
            "see https://example.com".into(),
            vec!["https://example.com".into()],
        ),
    );
    app.links_read.insert(1, vec!["https://example.com".into()]);
    app.waiting_inputs.insert(
        1,
        vec![super::super::attachments::Input::Bytes(
            "a.txt".into(),
            b"a".to_vec(),
        )],
    );
    app.delete_chat(1);
    assert!(app.waiting_inputs.is_empty());
    assert!(app.links_reading.is_empty() && app.links_read.is_empty());
}

#[test]
fn a_folder_dropped_on_a_chat_writing_a_reply_says_why_it_stays() {
    let mut app = app();
    let _cancelled = running(&mut app);
    let folder = crate::workspace::fixture();
    app.change_workspace(Some(&folder));
    assert!(app.state.chats[0].workspace.is_none());
    let toast = app.toast.as_ref().expect("the user is told");
    assert!(toast.message.contains("工作区"), "{}", toast.message);
    app.stop(1);
}

#[test]
fn reading_pages_can_be_stopped_and_the_message_then_goes_without_them() {
    let (settings, server) = service(
        "200 OK",
        r#"{"choices":[{"message":{"content":"Answered"},"finish_reason":"stop"}]}"#,
        1,
    );
    let mut app = app();
    app.state.settings.base_url = settings.base_url.clone();
    let directory = attach_store(&mut app);
    let draft = "what does https://example.com/slow say?";
    let keys = vec!["https://example.com/slow".to_owned()];
    app.state.chats[0].draft = draft.into();
    app.links_reading.insert(1, (draft.into(), keys.clone()));
    app.attachments_loading.insert(1);
    // Escape stops waiting; the message stays in the field.
    let context = egui::Context::default();
    let _ = context.run(
        egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        },
        |context| app.escape(context),
    );
    assert!(app.links_reading.is_empty() && app.attachments_loading.is_empty());
    assert_eq!(app.state.chats[0].draft, draft);
    assert!(app.state.chats[0].messages.is_empty());
    // The pages that arrive later are let go.
    let late = crate::storage::attachments::Repository::new(&app.store.as_ref().unwrap().path)
        .add_bytes("Slow page.md", b"late")
        .unwrap();
    let late_path = late.path.clone().unwrap();
    app.links_read(1, keys, vec![late], Vec::new());
    assert!(app.state.chats[0].draft_attachments.is_empty());
    assert!(!late_path.exists());
    // Sent now, the message goes at once, without reading the link again.
    app.start(draft.into());
    assert!(app.links_reading.is_empty());
    assert_eq!(app.state.chats[0].messages[0].content, draft);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !app.active.is_empty() && std::time::Instant::now() < deadline {
        app.events();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let requests = server.join().unwrap();
    assert!(!requests[0].contains("Source:"));
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn the_stop_button_beside_reading_from_the_web_stops_waiting() {
    let mut app = app();
    let draft = "what does https://example.com/slow say?";
    app.state.chats[0].draft = draft.into();
    app.links_reading
        .insert(1, (draft.into(), vec!["https://example.com/slow".into()]));
    app.attachments_loading.insert(1);
    let context = egui::Context::default();
    context.enable_accesskit();
    theme::apply(&context);
    chat_frame(&mut app, &context, vec![]);
    let output = chat_frame(&mut app, &context, vec![]);
    chat_frame(&mut app, &context, click_named(&output, "停止"));
    assert!(app.links_reading.is_empty() && app.attachments_loading.is_empty());
    assert_eq!(app.state.chats[0].draft, draft);
    assert_eq!(app.links_read[&1], ["https://example.com/slow"]);
}

#[test]
fn files_copied_in_file_explorer_are_attached_when_pasted() {
    // File Explorer puts no text on the clipboard, so only the files are there to find.
    let mut app = app();
    let _store = attach_store(&mut app);
    let root = crate::workspace::fixture();
    let note = root.join("note.txt");
    std::fs::write(&note, "copied").unwrap();
    crate::platform::copied::copy(vec![note]);
    app.paste_image();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while app.state.chats[0].draft_attachments.is_empty() && std::time::Instant::now() < until {
        app.events();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let attached = &app.state.chats[0].draft_attachments;
    assert_eq!(attached.len(), 1);
    assert_eq!(attached[0].name, "note.txt");
    // A folder copied on its own becomes the chat's workspace, as a dropped one does.
    crate::platform::copied::copy(vec![root.clone()]);
    app.paste_image();
    let opened = crate::workspace::Workspace::open(&root).unwrap().root;
    assert_eq!(app.state.chats[0].workspace.as_ref(), Some(&opened));
    crate::platform::copied::copy(Vec::new());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn long_pasted_text_is_attached_as_a_text_file() {
    let mut app = app();
    let directory = attach_store(&mut app);
    let log: String = (1..=600).map(|line| format!("line {line}\n")).collect();
    app.paste_text(log.clone());
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while app.state.chats[0].draft_attachments.is_empty() && std::time::Instant::now() < until {
        app.events();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let attached = &app.state.chats[0].draft_attachments;
    assert_eq!(attached.len(), 1);
    assert_eq!(attached[0].name, "粘贴的文本.txt");
    let mut file = attached[0].clone();
    crate::storage::attachments::hydrate(&mut file).unwrap();
    assert_eq!(file.text(), Some(log.as_str()));
    let wait = |app: &mut JanusApp| {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while app.attachments_loading.contains(&1) && std::time::Instant::now() < until {
            app.events();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    // A copied terminal log goes without its colour codes and other control characters.
    let colored: String = (1..=600)
        .map(|line| format!("\u{1b}[31mERROR\u{1b}[0m line {line}\u{8}\0\u{1b}]0;title\u{7}\n"))
        .collect();
    app.state.chats[0].draft_attachments.clear();
    app.paste_text(colored);
    wait(&mut app);
    let mut file = app.state.chats[0].draft_attachments[0].clone();
    crate::storage::attachments::hydrate(&mut file).unwrap();
    assert!(
        file.text()
            .unwrap()
            .starts_with("ERROR line 1\nERROR line 2\n")
    );
    // Text that cannot go as a file, here past the eighth attachment, goes back into the
    // field instead of being lost.
    let attached = app.state.chats[0].draft_attachments[0].clone();
    app.state.chats[0].draft_attachments = vec![attached; 8];
    app.state.chats[0].draft = "see: ".into();
    app.paste_text(log.clone());
    wait(&mut app);
    assert_eq!(app.state.chats[0].draft, format!("see: {log}"));
    let toast = &app.toast.as_ref().expect("the user is told").message;
    assert!(toast.contains("8") && toast.contains("输入框"), "{toast}");
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn files_read_for_a_chat_before_it_was_deleted_do_not_end_the_wait_for_later_ones() {
    let mut app = app();
    // Files dropped in the chat are being read when it is deleted and brought back.
    app.attachments_loading.insert(1);
    app.attachment_loads.insert(1, 1);
    app.delete_chat(1);
    assert!(app.attachment_loads.is_empty() && app.attachments_loading.is_empty());
    app.undo_delete();
    assert!(app.state.chats.iter().any(|chat| chat.id == 1));
    // Others dropped since are read as a second load, which sending waits for.
    app.attachments_loading.insert(1);
    app.attachment_loads.insert(1, 2);
    app.attachments_added(1, 1, Ok(Vec::new()), vec!["first".into()], Vec::new());
    assert!(app.attachments_loading.contains(&1), "the wait goes on");
    let draft = app
        .state
        .chats
        .iter()
        .find(|chat| chat.id == 1)
        .unwrap()
        .draft
        .clone();
    assert!(
        !draft.contains("first"),
        "nothing of the earlier load comes back"
    );
    app.attachments_added(1, 2, Ok(Vec::new()), Vec::new(), Vec::new());
    assert!(!app.attachments_loading.contains(&1));
}

#[test]
fn files_read_while_their_chat_is_deleted_are_saved_once_it_is_brought_back() {
    let mut app = app();
    app.attachments_loading.insert(1);
    app.attachment_loads.insert(1, 1);
    app.delete_chat(1);
    let revision = |app: &super::JanusApp| {
        let deleted = app
            .deleted
            .as_ref()
            .expect("the chat waits to be brought back");
        deleted
            .chats
            .iter()
            .find(|(_, chat)| chat.id == 1)
            .unwrap()
            .1
            .revision()
    };
    let before = revision(&app);
    let file = crate::domain::attachment::Attachment {
        id: "note".into(),
        name: "note.txt".into(),
        media_type: "text/plain".into(),
        byte_len: 5,
        path: None,
        data: Some(std::sync::Arc::from(b"hello".as_slice())),
    };
    app.attachments_added(1, 1, Ok(vec![file]), Vec::new(), Vec::new());
    // A chat is written again only when its revision moved, so the file would be
    // missing after a restart had it not.
    assert_ne!(revision(&app), before);
    app.undo_delete();
    let chat = app.state.chats.iter().find(|chat| chat.id == 1).unwrap();
    assert_eq!(chat.draft_attachments.len(), 1);
}

#[test]
fn an_attachment_card_clicked_opens_its_preview_and_escape_closes_it() {
    let mut app = app();
    let context = egui::Context::default();
    let file = crate::domain::attachment::Attachment {
        id: "note".into(),
        name: "note.txt".into(),
        media_type: "text/plain".into(),
        byte_len: 5,
        path: None,
        data: Some(std::sync::Arc::from(b"hello".as_slice())),
    };
    let _ = context.run(egui::RawInput::default(), |context| {
        crate::ui::components::attachment_preview::request(context, &file);
        app.attachment_preview_window(context);
    });
    assert!(app.attachment_preview.is_some() && app.dialog_open());
    app.focus_input = false;
    let _ = context.run(
        egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        },
        |context| app.escape(context),
    );
    assert!(app.attachment_preview.is_none());
    assert!(app.focus_input, "the message field takes the keys again");
}
