use super::*;

#[test]
fn chat_mode_never_advertises_or_executes_workspace_tools() {
    let (mut settings, server) = service(
        "200 OK",
        r#"{"choices":[{"message":{"tool_calls":[{"id":"c1","type":"function","function":{"name":"write_file","arguments":"{\"path\":\"file.txt\",\"content\":\"unexpected\"}"}}]}}]}"#,
        1,
    );
    settings.model = "chat-no-tools".into();
    let error = run_request(stream_chat(
        &settings,
        &[Message {
            replay: None,
            attachments: Vec::new(),
            reasoning_content: None,
            role: Role::User,
            content: "hello".into(),
        }],
        |_| {},
        |_| {},
    ))
    .unwrap_err();
    assert!(error.contains("未选择工作区，不能调用本地工具"));
    let requests = server.join().unwrap();
    let payload: Value =
        serde_json::from_str(requests[0].split_once("\r\n\r\n").unwrap().1).unwrap();
    assert!(payload.get("tools").is_none());
}
