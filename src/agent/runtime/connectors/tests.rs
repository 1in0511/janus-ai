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
    let (mut settings, service) = scripted_service(
        script
            .iter()
            .map(|body| ("200 OK", "application/json", body.as_str()))
            .collect(),
    );
    set_protocol(&mut settings, inference::Api::Chat);
    settings.model = "fixture".into();
    let mut context = crate::domain::model::ModelContext::new(
        128_000,
        None,
        crate::domain::model::ContextSource::ModelsDev,
    )
    .unwrap();
    context.images = Some(takes_images);
    settings.model_contexts.insert("fixture".into(), context);
    settings.mcp_servers = vec![mcp::tests::fake(server)];
    let tools = SessionTools::connectors().unwrap();
    let transcript = vec![
        Message::text(Role::User, "earlier question"),
        Message::text(Role::Assistant, "earlier answer"),
        Message::text(Role::User, "echo hi"),
    ];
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
            tools: Some(&tools),
            interaction: None,
        }
        .run(
            |reply| crate::agent::session_fixture::apply(&mut out, reply),
            |_| {},
            &Cancellation::default(),
        ),
    );
    result.unwrap();
    let bodies = service
        .join()
        .unwrap()
        .iter()
        .map(|request| serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap())
        .collect();
    (bodies, out)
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
    // The server runs in the home folder and is given no root to widen what it reaches.
    assert!(results[1].contains(r#""roots":[]"#), "{}", results[1]);
    let home = janus::paths::home_directory().unwrap();
    let home = home.file_name().unwrap().to_string_lossy();
    assert!(results[1].contains(home.as_ref()), "{}", results[1]);
    mcp::tests::retain_for(std::path::Path::new(""), &[]);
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
    mcp::tests::retain_for(std::path::Path::new(""), &[]);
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
fn long_results_keep_their_head_and_tail() {
    let short = "short".repeat(10);
    assert_eq!(clipped(&short), short);
    let long = format!("{}{}", "页".repeat(RESULT_BYTES), "end");
    let clipped = clipped(&long);
    assert!(clipped.len() < RESULT_BYTES + 100);
    assert!(clipped.starts_with('页') && clipped.ends_with("end"));
    assert!(clipped.contains("bytes left out"));
}
