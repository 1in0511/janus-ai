use super::*;
use crate::{
    domain::settings::{ModelService, ReasoningEffort, ReasoningKind, ReasoningProfile},
    inference::tests::support::{scripted_service, service, set_protocol},
};
use serde_json::json;

fn wait_for_reply(app: &mut JanusApp) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !app.active.is_empty() && Instant::now() < deadline {
        app.events();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(app.active.is_empty());
    for chat in &app.state.chats {
        assert!(chat.error.is_none(), "{:?}", chat.error);
    }
}

#[test]
fn new_chats_take_turns_between_services_and_every_chat_stays_with_its_own() {
    let text =
        |t: &str| json!({"choices":[{"message":{"content":t},"finish_reason":"stop"}]}).to_string();
    let write = json!({"choices":[{"message":{"tool_calls":[{"id":"call-route","type":"function",
        "function":{"name":"write_file","arguments":json!({"path":"route.txt","content":"routed"}).to_string()}}]},
        "finish_reason":"tool_calls"}]})
    .to_string();
    let written = text("written");
    let answer = text("A");
    let (mut first, server_a) = scripted_service(vec![
        ("200 OK", "application/json", &write),
        ("200 OK", "application/json", &written),
        ("200 OK", "application/json", &answer),
    ]);
    first.id = 10;
    first.model = "shared-model".into();
    first.api_key = "fixture-a".into();
    first.known_models = vec!["shared-model".into(), "first-only".into()];
    let (mut second, server_b) = service(
        "200 OK",
        r#"{"output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"B"}]}],"status":"completed"}"#,
        1,
    );
    second.id = 20;
    set_protocol(&mut second, crate::inference::Api::Responses);
    second.model = "shared-model".into();
    second.api_key = "fixture-b".into();
    second.known_models = vec!["shared-model".into(), "second-only".into()];
    let mut app = app();
    set_protocol(&mut first, crate::inference::Api::Chat);
    app.state.settings.connection = first.connection;
    app.state.settings.other_services = vec![second.connection];
    app.state.settings.chat_model = "shared-model".into();
    let root = crate::workspace::fixture();
    app.state.chats[0].workspace = Some(root.clone());
    assert_eq!(
        app.state.settings.model_names(),
        ["first-only", "second-only", "shared-model"]
    );
    let mut other = Chat::new(2);
    other.workspace = Some(root.clone());
    app.state.chats.push(other);
    for (chat, expected) in [(1, 10), (2, 20), (1, 10)] {
        app.select_chat(chat);
        // Opening a menu and estimating context cannot consume a route.
        assert_eq!(app.next_route(Some(chat)).unwrap().id, expected);
        assert_eq!(app.next_route(Some(chat)).unwrap().id, expected);
        app.start("Work on this instruction".into());
        wait_for_reply(&mut app);
        assert_eq!(app.display_settings(chat).id, expected);
    }
    // A service that no longer has the model, or is gone, gives the chat up.
    app.state.settings.other_services.clear();
    assert_eq!(app.next_route(Some(2)).unwrap().id, 10);
    let requests_a = server_a.join().unwrap();
    let requests_b = server_b.join().unwrap();
    assert_eq!(requests_a.len(), 3);
    for request in &requests_a {
        assert!(request.starts_with("POST /v1/chat/completions "));
        assert!(request.contains("Bearer fixture-a"));
        assert!(!request.contains("fixture-b"));
    }
    // The tool continuation stayed on the service that issued the call: A's second
    // request carries the write_file result instead of round-robining to B.
    assert!(requests_a[1].contains("call-route"), "{}", requests_a[1]);
    assert!(requests_b[0].starts_with("POST /v1/responses "));
    assert!(requests_b[0].contains("Bearer fixture-b"));
    assert!(!requests_b[0].contains("fixture-a"));
    assert_eq!(
        std::fs::read_to_string(root.join("route.txt")).unwrap(),
        "routed"
    );
    app.stop(1);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn pooled_models_reasoning_and_selection_survive_service_editing_and_configuration_changes() {
    let mut app = app();
    app.state.settings.model = "shared-model".into();
    app.state.settings.chat_model = "shared-model".into();
    app.state
        .settings
        .reasoning
        .insert("shared-model".into(), ReasoningEffort::High);
    let profile = |levels| ReasoningProfile {
        kind: ReasoningKind::OpenAi,
        levels,
        budget: None,
        controls: Default::default(),
        default: None,
    };
    app.state.settings.reasoning_profiles.insert(
        "shared-model".into(),
        profile(vec![
            ReasoningEffort::Low,
            ReasoningEffort::High,
            ReasoningEffort::Max,
        ]),
    );
    app.state.settings.other_services.push(ModelService {
        id: 2,

        base_url: "https://second.example/v1".into(),
        model: "another-model".into(),
        known_models: vec!["shared-model".into(), "another-model".into()],
        reasoning_profiles: [(
            "shared-model".into(),
            profile(vec![ReasoningEffort::Low, ReasoningEffort::High]),
        )]
        .into(),
        ..Default::default()
    });
    let shared = app.state.settings.model_reasoning("shared-model").unwrap();
    assert_eq!(shared.levels, [ReasoningEffort::Low, ReasoningEffort::High]);
    assert_eq!(
        shared.display_label(ReasoningEffort::Off, &app.state.settings),
        "关闭"
    );
    assert_eq!(
        shared.value_label(ReasoningEffort::Off, &app.state.settings),
        "none"
    );
    assert_eq!(
        app.take_route_for(1, "shared-model").unwrap().reasoning["shared-model"],
        ReasoningEffort::High
    );
    app.state.settings.switch_service(2);
    assert_eq!(app.state.settings.selected_model(), "shared-model");
    let next = app.take_route_for(1, "shared-model").unwrap();
    assert_eq!(next.id, 2);
    assert_eq!(next.reasoning["shared-model"], ReasoningEffort::High);
    let saved: Settings =
        serde_json::from_str(&serde_json::to_string(&app.state.settings).unwrap()).unwrap();
    assert_eq!(saved.selected_model(), "shared-model");
    app.state.settings.connection.base_url.clear();
    assert_eq!(app.next_route(Some(1)).unwrap().id, 1);
}

#[test]
fn model_discovery_is_scoped_to_each_service_and_partial_failures_keep_other_models_usable() {
    let mut app = app();
    app.state.settings.other_services.push(ModelService {
        id: 2,

        base_url: "https://second.example/v1".into(),
        ..Default::default()
    });
    app.refresh_models();
    let generation = app.models_generation;
    assert_eq!(app.background_requests.len(), 2);
    (app.emit)(Event::Models {
        service: 2,
        generation,
        result: Ok(vec!["second-model".into()]),
    });
    app.events();
    assert!(app.models_loading);
    assert!(
        app.state
            .settings
            .model_names()
            .contains(&"second-model".into())
    );
    assert_eq!(app.state.settings.model, "original-model");
    (app.emit)(Event::Models {
        service: 1,
        generation,
        result: Err("fixture failure".into()),
    });
    app.events();
    assert!(!app.models_loading);
    app.state.settings.chat_model = "second-model".into();
    assert_eq!(app.next_route(Some(1)).unwrap().id, 2);
    (app.emit)(Event::ModelReasoning {
        service: 2,
        generation: generation - 1,
        profiles: Default::default(),
    });
    app.events();
    assert_eq!(
        app.state.settings.other_services[0].known_models,
        ["second-model"]
    );
}

#[test]
fn a_chat_sends_its_own_instructions_after_the_default_ones() {
    let answer = json!({"choices":[{"message":{"content":"Aye"},"finish_reason":"stop"}],
        "usage":{"prompt_tokens":120,"completion_tokens":2}})
    .to_string();
    let (mut service, server) = scripted_service(vec![
        ("200 OK", "application/json", &answer),
        ("200 OK", "application/json", &answer),
    ]);
    set_protocol(&mut service, crate::inference::Api::Chat);
    service.model = "fixture-model".into();
    let mut app = app();
    app.state.settings.connection = service.connection;
    app.state.settings.chat_model = "fixture-model".into();
    app.state.settings.instructions = "Be brief.".into();
    app.state.chats[0].instructions = "  Answer as a ship's cook.\n".into();
    app.start("What is for dinner?".into());
    wait_for_reply(&mut app);
    // The model step keeps what the call used, for the reply's token count and cost.
    let used: Vec<_> = app.state.chats[0]
        .traces
        .iter()
        .flat_map(|trace| &trace.steps)
        .filter_map(|step| step.usage)
        .collect();
    assert_eq!(
        used,
        [crate::domain::execution::Usage {
            input: 120,
            output: 2,
            ..Default::default()
        }]
    );
    // The meter still reads this chat's last call with its instructions in place.
    assert!(
        app.state.chats[0]
            .context_usage
            .as_ref()
            .is_some_and(|usage| usage.matches(&app.display_settings(1)))
    );
    app.state.chats[0].instructions.clear();
    app.start("And tomorrow?".into());
    // It stays in sight while the next reply is on its way.
    assert!(app.state.chats[0].context_usage.is_some());
    wait_for_reply(&mut app);
    let system = |request: &str| {
        let body: serde_json::Value =
            serde_json::from_str(&request[request.find("\r\n\r\n").unwrap() + 4..]).unwrap();
        assert_eq!(body["messages"][0]["role"], "system");
        body["messages"][0]["content"].as_str().unwrap().to_owned()
    };
    let requests = server.join().unwrap();
    let first = system(&requests[0]);
    assert!(
        first.ends_with(
            "\n\nUser preferences:\nBe brief.\n\nFor this chat:\nAnswer as a ship's cook."
        ),
        "{first}"
    );
    let second = system(&requests[1]);
    assert!(
        second.ends_with("\n\nUser preferences:\nBe brief."),
        "{second}"
    );
}

#[test]
fn a_saved_prompt_picked_with_a_slash_goes_out_around_the_message() {
    let answer =
        json!({"choices":[{"message":{"content":"Hello"},"finish_reason":"stop"}]}).to_string();
    let (mut service, server) = scripted_service(vec![("200 OK", "application/json", &answer)]);
    set_protocol(&mut service, crate::inference::Api::Chat);
    service.model = "fixture-model".into();
    let mut app = app();
    app.state.settings.connection = service.connection;
    app.state.settings.chat_model = "fixture-model".into();
    app.state.settings.prompts = vec![crate::domain::settings::SavedPrompt {
        name: "translate".into(),
        prompt: "Translate into English: {{input}}".into(),
    }];
    app.state.chats[0].draft.clear();
    app.focus_input = true;
    let context = egui::Context::default();
    theme::apply(&context);
    let frame = |app: &mut JanusApp, events: Vec<egui::Event>| {
        let _ = context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                events,
                ..Default::default()
            },
            |context| app.draw(context),
        );
    };
    let enter = || {
        vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]
    };
    frame(&mut app, vec![]);
    frame(&mut app, vec![egui::Event::Text("/tra".into())]);
    frame(&mut app, vec![]);
    frame(&mut app, enter());
    let chat = &app.state.chats[0];
    assert_eq!(chat.draft, "");
    assert_eq!(
        chat.draft_command
            .as_ref()
            .map(|command| command.name.as_str()),
        Some("translate")
    );
    assert!(app.active.is_empty(), "picking sends nothing");
    frame(&mut app, vec![egui::Event::Text("bonjour".into())]);
    frame(&mut app, enter());
    wait_for_reply(&mut app);
    let chat = &app.state.chats[0];
    assert_eq!(chat.messages[0].content, "bonjour");
    assert_eq!(chat.commands[&0].name, "translate");
    assert!(chat.draft_command.is_none());
    let request = server.join().unwrap().remove(0);
    let body: serde_json::Value =
        serde_json::from_str(&request[request.find("\r\n\r\n").unwrap() + 4..]).unwrap();
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(
        messages.last().unwrap(),
        &json!({"role":"user","content":"Translate into English: bonjour"})
    );
}

#[test]
fn thinking_a_model_closes_without_opening_leaves_the_reply_when_it_ends() {
    let chunk = |text: &str, done: bool| {
        let mut value = json!({"choices":[{"delta":{"content":text}}]});
        if done {
            value["choices"][0]["finish_reason"] = json!("stop");
        }
        format!("data: {value}\n\n")
    };
    let stream = [
        chunk("先想一想。\n", false),
        chunk("</think>\n\n答案", false),
        chunk("是 42。", true),
        "data: [DONE]\n\n".into(),
    ]
    .concat();
    let (mut service, server) = scripted_service(vec![("200 OK", "text/event-stream", &stream)]);
    set_protocol(&mut service, crate::inference::Api::Chat);
    service.model = "fixture-model".into();
    let mut app = app();
    app.state.settings.connection = service.connection;
    app.state.settings.chat_model = "fixture-model".into();
    app.start("问题".into());
    wait_for_reply(&mut app);
    let chat = &app.state.chats[0];
    assert_eq!(chat.messages.last().unwrap().content, "答案是 42。");
    let thinking: String = chat
        .traces
        .last()
        .unwrap()
        .steps
        .iter()
        .map(|step| step.thinking.as_str())
        .collect();
    assert!(thinking.contains("先想一想。"), "{thinking}");
    server.join().unwrap();
}

#[test]
fn a_reply_that_is_only_thinking_closed_without_opening_shows_none_of_it_as_the_reply() {
    let stream = [
        format!(
            "data: {}\n\n",
            json!({"choices":[{"delta":{"content":"先想一想。\n</think>\n"},"finish_reason":"stop"}]})
        ),
        "data: [DONE]\n\n".into(),
    ]
    .concat();
    let answer = format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({"choices":[{"delta":{"content":"答案"},"finish_reason":"stop"}]})
    );
    // Without a workspace, and with one, where the round may call tools: there it is no
    // reply, and the round goes once more.
    for workspace in [false, true] {
        let mut script = vec![("200 OK", "text/event-stream", stream.as_str())];
        if workspace {
            script.push(("200 OK", "text/event-stream", answer.as_str()));
        }
        let (mut service, server) = scripted_service(script);
        set_protocol(&mut service, crate::inference::Api::Chat);
        service.model = "fixture-model".into();
        let mut app = app();
        app.state.settings.connection = service.connection;
        app.state.settings.chat_model = "fixture-model".into();
        let root = crate::workspace::fixture();
        if workspace {
            app.state.chats[0].workspace = Some(root.clone());
        }
        app.start("问题".into());
        let deadline = Instant::now() + Duration::from_secs(5);
        while !app.active.is_empty() && Instant::now() < deadline {
            app.events();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.active.is_empty());
        let chat = &app.state.chats[0];
        let last = chat.messages.last().unwrap();
        assert!(
            !last.content.contains("</think>"),
            "{workspace}: {}",
            last.content
        );
        assert!(
            !last.content.contains("先想一想"),
            "{workspace}: {}",
            last.content
        );
        assert_eq!(chat.error, None, "{workspace}");
        if workspace {
            assert_eq!(last.content, "答案");
        }
        server.join().unwrap();
        app.stop(1);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn a_message_queued_in_a_chat_out_of_view_goes_to_that_chat_s_model() {
    let reply =
        json!({"choices":[{"message":{"content":"answer"},"finish_reason":"stop"}]}).to_string();
    let (mut service, server) = scripted_service(vec![("200 OK", "application/json", &reply)]);
    set_protocol(&mut service, crate::inference::Api::Chat);
    service.known_models = vec!["model-a".into(), "model-b".into()];
    let mut app = app();
    app.state.settings.connection = service.connection;
    let answered = |chat: &mut Chat, model: &str| {
        chat.begin("Question".into());
        chat.start_trace(1);
        let mut step = crate::domain::execution::Step::new(
            "model:1".into(),
            crate::domain::execution::StepKind::Model,
            "model".into(),
        );
        step.model = Some(model.into());
        step.finish(crate::domain::execution::StepStatus::Completed, "done");
        chat.update_step(1, step);
        chat.append_answer("Answer");
    };
    answered(&mut app.state.chats[0], "model-a");
    let mut second = Chat::new(2);
    answered(&mut second, "model-b");
    app.state.chats.push(second);
    app.next_chat = 3;
    app.select_chat(1);
    // Queued in the first chat while its reply was written, it goes when the reply ends,
    // after the user has opened the second.
    app.state.chats[0].draft = "follow-up".into();
    app.send_after.insert(1);
    app.select_chat(2);
    assert_eq!(app.state.settings.selected_model(), "model-b");
    app.send_waiting(1);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !app.active.is_empty() && Instant::now() < deadline {
        app.events();
        std::thread::sleep(Duration::from_millis(5));
    }
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 1);
    assert!(
        requests[0].contains("\"model\":\"model-a\""),
        "{}",
        requests[0]
    );
    // The chat in view keeps its own.
    assert_eq!(app.state.settings.selected_model(), "model-b");
}
