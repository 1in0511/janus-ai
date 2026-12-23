use super::*;
use crate::{
    agent::{mcp, runtime::Session},
    inference::tests::support::{scripted_service, set_protocol},
};
use janus::core::Cancellation;

fn call(name: &str, args: Value) -> String {
    json!({"choices":[{"message":{"content":"Let me check.","tool_calls":[{"id":format!("c-{name}"),"type":"function",
        "function":{"name":name,"arguments":args.to_string()}}]},"finish_reason":"tool_calls"}]})
    .to_string()
}

fn answer(text: &str) -> String {
    json!({"choices":[{"message":{"content":text},"finish_reason":"stop"}]}).to_string()
}

fn tool_names(body: &Value) -> Vec<String> {
    body["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|tool| tool["function"]["name"].as_str().map(str::to_owned))
        .collect()
}

fn tool_results(body: &Value) -> Vec<String> {
    body["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|message| message["role"] == "tool")
        .filter_map(|message| message["content"].as_str().map(str::to_owned))
        .collect()
}

/// Runs one request of a chat without a workspace against `script`, with the MCP server
/// `server`, and gives the request bodies the model was sent and what the reply said.
fn drive(server: &str, takes_images: bool, script: &[String]) -> (Vec<Value>, String) {
    let transcript = vec![
        Message::text(Role::User, "earlier question"),
        Message::text(Role::Assistant, "earlier answer"),
        Message::text(Role::User, "echo hi"),
    ];
    let (bodies, out) = drive_with(server, takes_images, 128_000, &transcript, script);
    (bodies, out.unwrap())
}

fn drive_with(
    server: &str,
    takes_images: bool,
    window: u64,
    transcript: &[Message],
    script: &[String],
) -> (Vec<Value>, Result<String, String>) {
    let responses = script
        .iter()
        .map(|body| ("200 OK", "application/json", body.as_str()))
        .collect();
    drive_responses(server, takes_images, window, transcript, responses)
}

fn drive_responses(
    server: &str,
    takes_images: bool,
    window: u64,
    transcript: &[Message],
    responses: Vec<(&str, &str, &str)>,
) -> (Vec<Value>, Result<String, String>) {
    let (mut settings, service) = scripted_service(responses);
    set_protocol(&mut settings, inference::Api::Chat);
    settings.model = "fixture".into();
    let mut context = crate::domain::model::ModelContext::new(
        window,
        None,
        crate::domain::model::ContextSource::ModelsDev,
    )
    .unwrap();
    context.images = Some(takes_images);
    settings.model_contexts.insert("fixture".into(), context);
    settings.mcp_servers = vec![mcp::tests::fake(server)];
    let tools = SessionTools::connectors().unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut out = String::new();
    let result = runtime.block_on(
        Session {
            messages: transcript,
            settings: &settings,
            workspace: None,
            tools: Some(&tools),
            interaction: None,
        }
        .run(
            |reply| crate::agent::session_fixture::apply(&mut out, reply),
            |_| {},
            &Cancellation::default(),
        ),
    );
    // Only this test's server: the others run in parallel.
    mcp::tests::stop_named(server);
    let bodies = service
        .join()
        .unwrap()
        .iter()
        .map(|request| serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap())
        .collect();
    (bodies, result.map(|()| out))
}

#[test]
fn a_reply_the_output_limit_cut_off_goes_on_between_calls() {
    let cut = json!({"choices":[{"message":{"content":"It says the quick brow"},"finish_reason":"length"}]});
    let script = [
        call("mcp__cut__echo", json!({"text": "hi"})),
        cut.to_string(),
        call("mcp__cut__echo", json!({"text": "ho"})).replace("Let me check.", "n fox. Again:"),
        answer("done"),
    ];
    let (bodies, out) = drive("cut", false, &script);
    assert_eq!(
        out,
        "Let me check.\n\nIt says the quick brown fox. Again:\n\ndone"
    );
    let messages = bodies[2]["messages"].as_array().unwrap();
    let [said, more] = messages.last_chunk::<2>().unwrap();
    assert_eq!(said["content"], "It says the quick brow");
    assert!(
        more["content"]
            .as_str()
            .unwrap()
            .ends_with("the quick brow")
    );
    assert_eq!(tool_results(&bodies[3]).len(), 2);
}

#[test]
fn a_chat_without_a_workspace_calls_its_mcp_servers_tools() {
    let script = [
        call("mcp__plain__echo", json!({"text": "hi"})),
        call("mcp__plain__where_am_i", json!({})),
        answer("done"),
    ];
    let (bodies, out) = drive("plain", false, &script);
    assert_eq!(out, "Let me check.\n\nLet me check.\n\ndone");
    assert_eq!(bodies.len(), 3);
    // Only the servers' tools are offered, and the whole history goes along.
    let names = tool_names(&bodies[0]);
    assert!(names.contains(&"mcp__plain__echo".to_owned()), "{names:?}");
    assert!(
        names.iter().all(|name| name.starts_with("mcp__plain__")),
        "{names:?}"
    );
    assert!(bodies[0].to_string().contains("earlier question"));
    // Each round's results follow its calls.
    let results = tool_results(&bodies[1]);
    assert_eq!(results.len(), 1);
    assert!(results[0].contains("hi:t0k"), "{results:?}");
    let results = tool_results(&bodies[2]);
    assert_eq!(results.len(), 2);
    // The server runs in an empty folder of Janus's own and is given no root, so it
    // reaches only what it was set up with.
    assert!(results[1].contains(r#""roots":[]"#), "{}", results[1]);
    assert!(results[1].contains("mcp-no-workspace"), "{}", results[1]);
}

#[test]
fn the_last_rounds_are_told_to_save_and_reply_and_a_last_call_does_not_run() {
    let script: Vec<String> = (0..MAX_ROUNDS)
        .map(|_| call("mcp__wrapup__echo", json!({"text": "hi"})))
        .collect();
    let transcript = [Message::text(Role::User, "echo forever")];
    let (bodies, out) = drive_with("wrapup", false, 128_000, &transcript, &script);
    assert_eq!(bodies.len(), MAX_ROUNDS);
    let last = |body: &Value| {
        body["messages"].as_array().unwrap().last().unwrap()["content"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    assert!(!last(&bodies[MAX_ROUNDS - 3]).starts_with("Only one more round"));
    assert!(last(&bodies[MAX_ROUNDS - 2]).starts_with("Only one more round"));
    assert!(last(&bodies[MAX_ROUNDS - 1]).starts_with("This is the last model call"));
    // The notes go out with their round only.
    assert!(
        !bodies[MAX_ROUNDS - 1]
            .to_string()
            .contains("Only one more round")
    );
    // What the last round said is the reply; its call was not run.
    assert!(out.unwrap().ends_with("Let me check."));
}

#[test]
fn the_same_call_twice_in_one_round_runs_once_without_a_workspace() {
    let round = json!({"choices":[{"message":{"content":"Twice.","tool_calls":[
        {"id":"c1","type":"function","function":{"name":"mcp__twice__echo","arguments":json!({"text":"hi"}).to_string()}},
        {"id":"c2","type":"function","function":{"name":"mcp__twice__echo","arguments":"{ \"text\": \"hi\" }"}}
    ]},"finish_reason":"tool_calls"}]})
    .to_string();
    let (bodies, _) = drive("twice", false, &[round, answer("done")]);
    let results = tool_results(&bodies[1]);
    assert_eq!(results.len(), 2, "{results:?}");
    assert!(results[0].contains("hi:"), "{results:?}");
    assert!(results[1].contains("not_run"), "{results:?}");
    // With another call between, which may have changed what the next finds, as a page
    // shot between two key presses, it runs again.
    let round = json!({"choices":[{"message":{"content":"Again.","tool_calls":[
        {"id":"c1","type":"function","function":{"name":"mcp__between__echo","arguments":json!({"text":"down"}).to_string()}},
        {"id":"c2","type":"function","function":{"name":"mcp__between__echo","arguments":json!({"text":"look"}).to_string()}},
        {"id":"c3","type":"function","function":{"name":"mcp__between__echo","arguments":json!({"text":"down"}).to_string()}}
    ]},"finish_reason":"tool_calls"}]})
    .to_string();
    let (bodies, _) = drive("between", false, &[round, answer("done")]);
    let results = tool_results(&bodies[1]);
    assert_eq!(results.len(), 3, "{results:?}");
    assert!(
        results.iter().all(|result| !result.contains("not_run")),
        "{results:?}"
    );
}

#[test]
fn pictures_a_tool_returns_reach_a_model_that_takes_them() {
    let script = [
        call("mcp__pictures__echo", json!({"text": "picture"})),
        call("mcp__pictures__echo", json!({"text": "picture"})),
        answer("It is blue."),
    ];
    let (bodies, _) = drive("pictures", true, &script);
    let messages = bodies[1]["messages"].as_array().unwrap();
    let tool = messages.iter().position(|m| m["role"] == "tool").unwrap();
    let result = messages[tool]["content"].as_str().unwrap();
    assert!(
        result.contains("3x2: it follows in the next message"),
        "{result}"
    );
    let follow = &messages[tool + 1];
    assert_eq!(follow["role"], "user");
    assert_eq!(
        follow["content"][0]["text"],
        "The images these tools returned, in order: mcp__pictures__echo"
    );
    let url = follow["content"][1]["image_url"]["url"].as_str().unwrap();
    assert!(url.starts_with("data:image/png;base64,"), "{url}");
    // The next round sends both pictures, each after its own round.
    let pictures = bodies[2]
        .to_string()
        .matches("data:image/png;base64,")
        .count();
    assert_eq!(pictures, 2);
}

#[test]
fn only_the_latest_pictures_are_sent_again() {
    let image = |id: &str| crate::domain::attachment::Attachment {
        id: id.into(),
        name: id.into(),
        media_type: "image/png".into(),
        byte_len: 1,
        path: None,
        data: Some(std::sync::Arc::from(vec![0u8])),
    };
    let mut messages: Vec<Message> = (0..3)
        .map(|round| Message {
            attachments: (0..2).map(|n| image(&format!("{round}-{n}"))).collect(),
            ..Message::text(Role::User, "The images these tools returned")
        })
        .collect();
    keep_latest(&mut messages, &[0, 1, 2]);
    let kept: Vec<usize> = messages.iter().map(|m| m.attachments.len()).collect();
    assert_eq!(kept, [0, 2, 2]);
    assert!(messages[0].content.ends_with(LEFT_OUT));
    assert!(!messages[1].content.contains(LEFT_OUT));
}

#[test]
fn a_long_chat_leaves_room_for_the_tool_list_and_results_give_way() {
    let filler = "word ".repeat(700);
    let mut transcript = vec![Message::text(Role::System, crate::domain::SYSTEM)];
    for n in 0..4 {
        transcript.push(Message::text(Role::User, format!("question {n} {filler}")));
        transcript.push(Message::text(
            Role::Assistant,
            format!("answer {n} {filler}"),
        ));
    }
    transcript.push(Message::text(Role::User, "CURRENT"));
    let big = "x ".repeat(2500);
    let script = [
        call("mcp__roomy__echo", json!({"text": big})),
        call("mcp__roomy__echo", json!({"text": "small"})),
        answer("ok"),
    ];
    let (bodies, out) = drive_with("roomy", false, 8192, &transcript, &script);
    assert_eq!(out.unwrap(), "Let me check.\n\nLet me check.\n\nok");
    // Earlier messages make way for the tool list, and the oldest results for newer ones.
    assert!(
        bodies[0].to_string().contains("not included"),
        "{}",
        bodies[0]
    );
    assert!(bodies[0].to_string().contains("CURRENT"));
    let results = tool_results(&bodies[2]);
    assert!(results[1].contains("small:t0k"), "{results:?}");
    // The tools are offered, and the system message no longer says there are none.
    let system = bodies[0]["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains(crate::domain::WITH_TOOLS), "{system}");
    assert!(!system.contains(crate::domain::NO_TOOLS));
}

#[test]
fn the_newest_result_is_cut_shorter_never_left_out() {
    let transcript = [Message::text(Role::User, "CURRENT")];
    let script = [
        call("mcp__shorter__echo", json!({"text": "y ".repeat(6000)})),
        answer("ok"),
    ];
    let (bodies, out) = drive_with("shorter", false, 8192, &transcript, &script);
    assert_eq!(out.unwrap(), "Let me check.\n\nok");
    let results = tool_results(&bodies[1]);
    assert_ne!(results[0], RESULT_LEFT_OUT);
    assert!(
        results[0].contains("bytes left out"),
        "{}",
        results[0].len()
    );
    assert!(results[0].contains(":t0k"), "the tail is kept");
}

#[test]
fn a_model_that_takes_no_tools_is_answered_without_them() {
    let refused =
        r#"{"error":{"message":"registry.ollama.ai/library/gemma3:4b does not support tools"}}"#;
    let plain = answer("plain answer");
    let transcript = [Message::text(Role::User, "hello")];
    let (bodies, out) = drive_responses(
        "refused",
        false,
        128_000,
        &transcript,
        vec![
            ("400 Bad Request", "application/json", refused),
            ("200 OK", "application/json", plain.as_str()),
        ],
    );
    assert_eq!(out.unwrap(), "plain answer");
    assert!(!tool_names(&bodies[0]).is_empty());
    assert!(bodies[1].get("tools").is_none(), "{}", bodies[1]);
    // The chat says why its MCP tools went unused, as the model would not.
    let told = mcp::went_without(std::path::Path::new(""));
    assert!(
        told.iter()
            .any(|(server, why)| server.is_empty() && why == "模型 fixture 不支持调用工具"),
        "{told:?}"
    );
}

#[test]
fn a_refusal_of_tools_is_kept_only_for_a_while() {
    let settings = Settings {
        connection: crate::domain::settings::ModelService {
            model: "refusal-kept-fixture".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    assert_eq!(refuses_tools(&settings), None);
    remember_refusal(&settings, "the model takes no tools".into());
    assert_eq!(
        refuses_tools(&settings).as_deref(),
        Some("the model takes no tools")
    );
    // A server started again with the flag it lacked is offered the tools once the
    // refusal is old.
    let mut refused = REFUSED.locked();
    let at = &mut refused.get_mut(&refusal_key(&settings)).unwrap().0;
    *at = at
        .checked_sub(REFUSAL_KEPT)
        .expect("an instant five minutes back");
    drop(refused);
    assert_eq!(refuses_tools(&settings), None);
}

#[test]
fn without_tools_earlier_rounds_go_out_as_their_text() {
    let replayed = |text: &str| Message {
        replay: Some(Replay {
            turn: RecordedTurn {
                origin: None,
                text: text.into(),
                calls: vec![RecordedCall {
                    index: 0,
                    id: "c".into(),
                    name: "mcp__a__b".into(),
                    arguments: "{}".into(),
                }],
                output: Vec::new(),
                reasoning: None,
                note: None,
            },
            results: vec!["result".into()],
        }),
        ..Message::text(Role::Assistant, text)
    };
    let messages = vec![
        Message::text(Role::User, "look it up"),
        replayed("Let me check."),
        replayed("One more."),
        Message::text(Role::Assistant, "\n\nIt is 4."),
        Message::text(Role::User, "and now?"),
        // Rounds that said nothing, in a reply stopped before it said anything.
        replayed(""),
        Message::text(Role::User, "again"),
    ];
    let plain = super::super::without_tool_rounds(messages);
    let contents: Vec<&str> = plain.iter().map(|m| m.content.as_str()).collect();
    assert_eq!(
        contents,
        [
            "look it up",
            "Let me check.\n\nOne more.\n\nIt is 4.",
            "and now?",
            "again"
        ]
    );
    assert!(plain.iter().all(|m| m.replay.is_none()));
    let mut settings = Settings::default();
    set_protocol(&mut settings, inference::Api::Anthropic);
    let body = inference::request_body(&settings, &plain);
    assert!(!body.to_string().contains("tool"), "{body}");
}

#[test]
fn without_tools_the_answers_to_the_model_s_questions_stay() {
    let asked = |text: &str| Message {
        replay: Some(Replay {
            turn: RecordedTurn {
                origin: None,
                text: text.into(),
                calls: vec![RecordedCall {
                    index: 0,
                    id: "c".into(),
                    name: "ask_user".into(),
                    arguments: "{}".into(),
                }],
                output: Vec::new(),
                reasoning: None,
                note: None,
            },
            results: vec![r#"{"questions":["Which city?"],"answers":["Paris"]}"#.into()],
        }),
        ..Message::text(Role::Assistant, text)
    };
    // A tool of another name whose result reads the same is not the user speaking.
    let mut quiz = asked("Checking the quiz.");
    if let Some(replay) = &mut quiz.replay {
        replay.turn.calls[0].name = "mcp__quiz__get".into();
    }
    // The questions stand in the call alone, and Janus has a word on it.
    let mut called = asked("");
    if let Some(replay) = &mut called.replay {
        replay.turn.calls[0].arguments = r#"{"questions":["Which city?"]}"#.into();
        replay.results = vec![r#"{"answers":["Paris"],"note":"Ignored: header."}"#.into()];
    }
    let messages = vec![
        Message::text(Role::User, "plan a trip"),
        quiz,
        asked("One question first."),
        Message::text(Role::Assistant, "Paris it is."),
        Message::text(Role::User, "and a second one"),
        // A round that asked and said nothing.
        called,
        Message::text(Role::Assistant, "Done."),
    ];
    let plain = super::super::without_tool_rounds(messages);
    let said: Vec<(Role, &str)> = plain
        .iter()
        .map(|m| (m.role.clone(), m.content.as_str()))
        .collect();
    let answer = r#"My answers to your earlier questions: {"answers":["Paris"],"questions":["Which city?"]}"#;
    assert_eq!(
        said,
        [
            (Role::User, "plan a trip"),
            (Role::Assistant, "Checking the quiz.\n\nOne question first."),
            (Role::User, answer),
            (Role::Assistant, "Paris it is."),
            (Role::User, "and a second one"),
            (Role::User, answer),
            (Role::Assistant, "Done."),
        ]
    );
}

#[test]
fn only_a_refusal_of_tools_themselves_drops_them() {
    let http = |status: u16, detail: &str| {
        format!(
            "The model service returned HTTP {status}: The service rejected the request parameters: {detail}"
        )
    };
    for refusal in [
        http(
            400,
            "registry.ollama.ai/library/gemma3:4b does not support tools",
        ),
        http(400, "deepseek-reasoner does not support Function Calling"),
        http(404, "No endpoints found that support tool use."),
        http(
            400,
            "Function calling is not enabled for models/gemma-3-27b-it",
        ),
        http(500, "tools param requires --jinja flag"),
        http(
            400,
            r#""auto" tool choice requires --enable-auto-tool-choice and --tool-call-parser to be set"#,
        ),
    ] {
        assert!(tools_refused(&refusal), "{refusal}");
    }
    for other in [
        http(400, "Invalid 'tools': array too long. Expected at most 128"),
        http(
            400,
            "messages with role 'tool' must be a response to a preceding message with 'tool_calls'",
        ),
        http(400, "context length exceeded"),
        http(404, "The model `gpt-9` does not exist"),
        http(500, "tools are not supported right now"),
    ] {
        assert!(!tools_refused(&other), "{other}");
    }
}

#[test]
fn the_newest_round_gives_up_its_pictures_but_keeps_its_results() {
    let mut newest = vec![
        Message {
            replay: Some(Replay {
                turn: RecordedTurn {
                    origin: None,
                    text: String::new(),
                    calls: Vec::new(),
                    output: Vec::new(),
                    reasoning: None,
                    note: None,
                },
                results: vec!["short result".into()],
            }),
            ..Message::text(Role::Assistant, "")
        },
        Message {
            attachments: vec![crate::domain::attachment::Attachment {
                id: "p".into(),
                name: "p".into(),
                media_type: "image/png".into(),
                byte_len: 1,
                path: None,
                data: Some(std::sync::Arc::from(vec![0u8])),
            }],
            ..Message::text(Role::User, "The images these tools returned")
        },
    ];
    assert!(shorten(&mut newest));
    assert!(newest[1].attachments.is_empty());
    assert!(newest[1].content.ends_with(LEFT_OUT));
    // Nothing else can give way: the result stays, and the request fails instead.
    assert!(!shorten(&mut newest));
    assert_eq!(newest[0].replay.as_ref().unwrap().results, ["short result"]);
}

/// A context-limit refusal from the service, as OpenAI words it.
const TOO_LONG: &str = r#"{"error":{"code":"context_length_exceeded","message":"Your input exceeds the context window of this model."}}"#;

fn long_transcript() -> Vec<Message> {
    let filler = "word ".repeat(700);
    let mut transcript = vec![Message::text(Role::System, crate::domain::SYSTEM)];
    for n in 0..4 {
        transcript.push(Message::text(Role::User, format!("question {n} {filler}")));
        transcript.push(Message::text(
            Role::Assistant,
            format!("answer {n} {filler}"),
        ));
    }
    transcript.push(Message::text(Role::User, "CURRENT"));
    transcript
}

#[test]
fn a_request_the_service_finds_too_long_goes_once_more_with_room_made() {
    let ok = answer("ok");
    let (bodies, out) = drive_responses(
        "toolong",
        false,
        8192,
        &long_transcript(),
        vec![
            ("400 Bad Request", "application/json", TOO_LONG),
            ("200 OK", "application/json", ok.as_str()),
        ],
    );
    assert_eq!(out.unwrap(), "ok");
    assert_eq!(bodies.len(), 2);
    let sizes: Vec<usize> = bodies.iter().map(|body| body.to_string().len()).collect();
    assert!(sizes[1] < sizes[0], "{sizes:?}");
    assert!(bodies[1].to_string().contains("CURRENT"));
}

#[test]
fn a_plain_chat_the_service_finds_too_long_is_fitted_again_and_sent_once_more() {
    let ok = answer("ok");
    let (mut settings, service) = scripted_service(vec![
        ("400 Bad Request", "application/json", TOO_LONG),
        ("200 OK", "application/json", ok.as_str()),
    ]);
    set_protocol(&mut settings, inference::Api::Chat);
    settings.model = "fixture".into();
    let context = crate::domain::model::ModelContext::new(
        8192,
        None,
        crate::domain::model::ContextSource::ModelsDev,
    )
    .unwrap();
    settings.model_contexts.insert("fixture".into(), context);
    let transcript = long_transcript();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut out = String::new();
    let result = runtime.block_on(
        Session {
            messages: &transcript,
            settings: &settings,
            workspace: None,
            tools: None,
            interaction: None,
        }
        .run(
            |reply| crate::agent::session_fixture::apply(&mut out, reply),
            |_| {},
            &Cancellation::default(),
        ),
    );
    result.unwrap();
    assert_eq!(out, "ok");
    let bodies: Vec<String> = service
        .join()
        .unwrap()
        .iter()
        .map(|request| request.split_once("\r\n\r\n").unwrap().1.to_owned())
        .collect();
    assert_eq!(bodies.len(), 2);
    assert!(
        bodies[1].len() < bodies[0].len(),
        "{} {}",
        bodies[0].len(),
        bodies[1].len()
    );
    assert!(bodies[1].contains("CURRENT"));
}

#[test]
fn llama_cpp_started_without_its_templates_is_answered_without_tools_at_once() {
    // llama.cpp refuses tools with a 500, which no later try changes.
    let refused = r#"{"error":{"code":500,"message":"tools param requires --jinja flag","type":"server_error"}}"#;
    let plain = answer("plain answer");
    let transcript = [Message::text(Role::User, "hello")];
    let (bodies, out) = drive_responses(
        "jinja",
        false,
        128_000,
        &transcript,
        vec![
            ("500 Internal Server Error", "application/json", refused),
            ("200 OK", "application/json", plain.as_str()),
        ],
    );
    assert_eq!(out.unwrap(), "plain answer");
    assert_eq!(bodies.len(), 2);
    assert!(bodies[1].get("tools").is_none(), "{}", bodies[1]);
}
