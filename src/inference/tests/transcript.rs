use super::*;
use crate::domain::{Chat, SavedState, execution::StepStatus};
use crate::inference::Api;
use std::cell::RefCell;

#[test]
fn sqlite_restart_restores_ordered_tool_pairs_without_reexecuting_them() {
    let root = crate::workspace::fixture();
    let first = r#"{"choices":[{"message":{"content":"先读取。","tool_calls":[{"id":"read-1","type":"function","function":{"name":"list_directory","arguments":"{\"path\":\".\"}"}}]},"finish_reason":"tool_calls"}]}"#;
    let (mut settings, server) = scripted_service(vec![
        ("200 OK", "application/json", first),
        (
            "200 OK",
            "application/json",
            r#"{"choices":[{"message":{"content":"读取完成。"},"finish_reason":"stop"}]}"#,
        ),
    ]);
    settings.model = "history-fixture".into();
    let chat = RefCell::new(Chat::new(7));
    let messages = chat.borrow_mut().begin("检查目录".into());
    chat.borrow_mut().start_trace(1);
    run_request(crate::inference::tests::support::archived_exchange(
        &settings,
        &messages,
        &crate::workspace::Workspace::open(&root).unwrap(),
        |text| chat.borrow_mut().append_answer(&text),
        |step| chat.borrow_mut().apply_step(1, step),
    ))
    .unwrap();
    chat.borrow_mut().finish(None);
    server.join().unwrap();
    let store = crate::storage::Store::new(root.join("data/state.sqlite3"));
    store
        .save(&SavedState {
            chats: vec![chat.into_inner()],
            ..Default::default()
        })
        .unwrap();
    let mut state = crate::storage::Store::new(store.path.clone())
        .load()
        .unwrap();
    let chat = &mut state.chats[0];
    let context = chat.begin("继续".into());
    let body = request_body(&settings, &context, Api::Chat);
    let messages = body["messages"].as_array().unwrap();
    let position = messages
        .iter()
        .position(|m| m["tool_calls"][0]["id"] == "read-1")
        .unwrap();
    assert_eq!(messages[position]["content"], "先读取。");
    assert_eq!(messages[position + 1]["role"], "tool");
    assert_eq!(messages[position + 1]["tool_call_id"], "read-1");
    assert!(
        messages[position + 1]["content"]
            .as_str()
            .unwrap()
            .contains("entries")
    );
    assert_eq!(
        messages[position + 2]["content"].as_str().unwrap().trim(),
        "读取完成。"
    );
    assert_eq!(
        messages
            .iter()
            .filter(|m| m["content"] == "先读取。")
            .count(),
        1
    );

    // An interrupted action's progress snapshot is not a confirmed result.
    let tool = chat.traces[0]
        .steps
        .iter_mut()
        .find(|s| s.result_confirmed)
        .unwrap();
    tool.result_confirmed = false;
    tool.status = StepStatus::Failed;
    tool.output = r#"{"running":true,"stdout":"partial"}"#.into();
    let context = chat.context();
    let body = request_body(&settings, &context, Api::Chat);
    let unknown = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "tool")
        .unwrap();
    assert!(
        unknown["content"]
            .as_str()
            .unwrap()
            .contains("execution_status")
    );
    assert!(unknown["content"].as_str().unwrap().contains("unknown"));

    chat.restart_from(0, "重写指令").unwrap();
    assert!(
        !request_body(&settings, &chat.context(), Api::Chat)
            .to_string()
            .contains("read-1")
    );
    assert!(chat.traces.is_empty());
    fs::remove_dir_all(root).unwrap();
}
