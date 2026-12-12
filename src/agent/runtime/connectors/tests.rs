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

#[test]
fn a_chat_without_a_workspace_calls_its_mcp_servers_tools() {
    let script = [
        call("mcp__plain__echo", json!({"text": "hi"})),
        call("mcp__plain__where_am_i", json!({})),
        answer("done"),
    ];
    let (mut settings, server) = scripted_service(
        script
            .iter()
            .map(|body| ("200 OK", "application/json", body.as_str()))
            .collect(),
    );
    set_protocol(&mut settings, inference::Api::Chat);
    settings.model = "fixture".into();
    settings.mcp_servers = vec![mcp::tests::fake("plain")];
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
    assert_eq!(out, "Let me check.\n\nLet me check.\n\ndone");
    let bodies: Vec<Value> = server
        .join()
        .unwrap()
        .iter()
        .map(|request| serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap())
        .collect();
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
fn long_results_keep_their_head_and_tail() {
    let short = "short".repeat(10);
    assert_eq!(clipped(&short), short);
    let long = format!("{}{}", "页".repeat(RESULT_BYTES), "end");
    let clipped = clipped(&long);
    assert!(clipped.len() < RESULT_BYTES + 100);
    assert!(clipped.starts_with('页') && clipped.ends_with("end"));
    assert!(clipped.contains("bytes left out"));
}
