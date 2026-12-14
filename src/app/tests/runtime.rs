use super::*;
use crate::domain::execution::StepKind;
use serde_json::Value;
#[test]
#[ignore = "runs the desktop submission path against a local Ollama model"]
fn live_desktop_submission() {
    let workspace = tempfile::tempdir().unwrap();
    std::fs::write(workspace.path().join("sample.txt"), "alpha\nbeta\n").unwrap();
    let mut app = app();
    let settings = &mut app.state.settings;
    if std::env::var_os("JANUS_BENCH_READ_ONLY").is_some() {
        settings.disabled_tool_groups = crate::agent::tools::catalog::groups()
            .iter()
            .filter(|(group, _)| *group != "workspace-browser")
            .map(|(group, _)| group.to_string())
            .collect();
    }
    settings.provider = crate::domain::settings::Provider::Ollama;
    settings.base_url =
        std::env::var("JANUS_BENCH_URL").unwrap_or_else(|_| "http://127.0.0.1:11434".into());
    use crate::domain::settings::ApiProtocol;
    if let Some(protocol) = match std::env::var("JANUS_BENCH_PROTOCOL").as_deref() {
        Ok("chat") => Some(ApiProtocol::ChatCompletions),
        Ok("responses") => Some(ApiProtocol::Responses),
        Ok("anthropic") => Some(ApiProtocol::Anthropic),
        _ => None,
    } {
        settings.protocol = protocol;
        settings.provider = crate::domain::settings::Provider::OpenAi;
    }
    settings.model = std::env::var("JANUS_BENCH_MODEL").unwrap_or_else(|_| "qwen3:1.7b".into());
    if let Some(window) = std::env::var("JANUS_BENCH_CONTEXT")
        .ok()
        .and_then(|s| s.parse().ok())
    {
        settings.context_window_tokens = window;
    }
    settings.max_output_tokens = Some(
        std::env::var("JANUS_BENCH_OUTPUT")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(1536),
    );
    // A live run can target any gateway instead of only a local Ollama.
    if let Ok(base) = std::env::var("JANUS_API_BASE") {
        settings.base_url = base;
    }
    if let Ok(model) = std::env::var("JANUS_MODEL") {
        settings.model = model;
    }
    if let Ok(key) = std::env::var("JANUS_API_KEY") {
        settings.api_key = key;
    }
    settings.normalize();
    if let Ok(effort) = std::env::var("JANUS_BENCH_EFFORT") {
        let effort = serde_json::from_value(Value::String(effort)).unwrap();
        let model = settings.model.clone();
        settings.reasoning.insert(model, effort);
    }
    if let Ok(source) = std::env::var("JANUS_BENCH_SOURCE") {
        copy_tree(std::path::Path::new(&source), workspace.path());
    }
    if let Ok(data) = std::env::var("JANUS_BENCH_FILES") {
        for (name, contents) in
            serde_json::from_str::<std::collections::BTreeMap<String, String>>(&data).unwrap()
        {
            assert!(
                std::path::Path::new(&name).components().count() == 1
                    && matches!(
                        std::path::Path::new(&name).components().next(),
                        Some(std::path::Component::Normal(_))
                    )
            );
            std::fs::write(workspace.path().join(name), contents).unwrap();
        }
    }
    let data = tempfile::tempdir().unwrap();
    if let Ok(text) = std::env::var("JANUS_BENCH_ATTACHMENT") {
        let repository =
            crate::storage::attachments::Repository::new(&data.path().join("state.sqlite3"));
        app.state.chats[0].draft_attachments.push(
            repository
                .add_bytes("attachment.txt", text.as_bytes())
                .unwrap(),
        );
    }
    if std::env::var_os("JANUS_BENCH_NO_WORKSPACE").is_none() {
        app.state.chats[0].set_workspace(Some(workspace.path().canonicalize().unwrap()));
    }
    // JANUS_BENCH_HISTORY (a JSONL file of {"role","content"} lines) is an earlier
    // conversation the chat already holds before the first request, the way a long
    // session looks when the user comes back to it.
    if let Ok(path) = std::env::var("JANUS_BENCH_HISTORY") {
        let chat = &mut app.state.chats[0];
        for line in std::fs::read_to_string(path).unwrap().lines() {
            let entry: Value = serde_json::from_str(line).unwrap();
            chat.messages.push(crate::domain::Message {
                replay: None,
                attachments: Vec::new(),
                role: serde_json::from_value(entry["role"].clone()).unwrap(),
                content: entry["content"].as_str().unwrap().to_owned(),
                reasoning_content: None,
            });
        }
        println!("BENCH_HISTORY {}", chat.messages.len());
    }
    // JANUS_BENCH_TASKS (a JSON array) runs a whole conversation, one request after
    // another in the same chat, the way a user keeps working in one session.
    let tasks: Vec<String> = match std::env::var("JANUS_BENCH_TASKS") {
        Ok(json) => serde_json::from_str(&json).unwrap(),
        Err(_) => vec![
            std::env::var("JANUS_BENCH_TASK")
                .unwrap_or_else(|_| "Count the lines in sample.txt. /no_think".into()),
        ],
    };
    let timeout = std::env::var("JANUS_BENCH_TIMEOUT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(120);
    let conversation = tasks.len() > 1;
    for (turn, task) in tasks.iter().enumerate() {
        app.start(task.clone());
        let deadline = Instant::now() + Duration::from_secs(timeout);
        while !app.active.is_empty() && Instant::now() < deadline {
            app.events();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(app.active.is_empty(), "turn {turn} timed out");
        if conversation {
            let chat = &mut app.state.chats[0];
            let answer = chat.messages.last().map(|m| m.content.clone());
            println!(
                "BENCH_TURN {}",
                serde_json::json!({"turn": turn, "answer": answer, "error": chat.error})
            );
            // A user would read the error and carry on with the next request.
            chat.error = None;
        }
    }
    // A harness that judges the run by the files it left behind needs them to
    // outlive the temporary workspace.
    if let Ok(keep) = std::env::var("JANUS_BENCH_KEEP_WORKSPACE") {
        copy_tree(workspace.path(), std::path::Path::new(&keep));
    }
    let chat = &app.state.chats[0];
    let confirmed = chat
        .traces
        .iter()
        .flat_map(|t| &t.steps)
        .filter(|s| s.kind == StepKind::Tool && s.result_confirmed)
        .count();
    println!("BENCH_TOOL_RESULTS {confirmed}");
    // Every tool call with its arguments, so a harness can check what the agent touched.
    for step in chat.traces.iter().flat_map(|t| &t.steps) {
        if step.kind == StepKind::Tool {
            println!(
                "BENCH_TOOL {}",
                serde_json::json!({"title": step.title, "arguments": step.arguments})
            );
        }
    }
    if !conversation {
        assert!(chat.error.is_none(), "{:?}", chat.error);
    }
    println!("BENCH_ANSWER {}", chat.messages.last().unwrap().content);
    if let Ok(expected) = std::env::var("JANUS_BENCH_EXPECT_JSON") {
        let actual: Value = serde_json::from_str(&chat.messages.last().unwrap().content).unwrap();
        assert_eq!(actual, serde_json::from_str::<Value>(&expected).unwrap());
    }
    assert_eq!(
        std::fs::read_to_string(workspace.path().join("sample.txt")).unwrap(),
        "alpha\nbeta\n"
    );
}

/// Copy regular files and directories from `from` into `to`, recursively; links are
/// skipped.
fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_tree(&entry.path(), &target);
        } else if kind.is_file() {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

#[test]
fn retired_analysis_command_and_profiles_cannot_select_a_second_runtime() {
    use crate::inference::{
        Api,
        tests::support::{service, set_protocol},
    };
    use serde_json::json;
    let root = tempfile::tempdir().unwrap();
    let (endpoint, server) = service(
        "200 OK",
        r#"{"choices":[{"message":{"content":"received"},"finish_reason":"stop"}]}"#,
        1,
    );
    let mut app = app();
    let mut previous = serde_json::to_value(&app.state.settings).unwrap();
    previous["agent_profiles"] =
        json!({"retired-role":{"instructions":"archived-role-sentinel","team_member":true}});
    app.state.settings = serde_json::from_value(previous).unwrap();
    app.state.settings.base_url = endpoint.base_url.clone();
    set_protocol(&mut app.state.settings, Api::Chat);
    app.state.chats[0].set_workspace(Some(root.path().canonicalize().unwrap()));
    app.state.chats[0].begin("previous-user-sentinel".into());
    app.state.chats[0].append_answer("previous-answer-sentinel");
    app.start("/analyze inspect this material".into());
    let until = Instant::now() + Duration::from_secs(5);
    while !app.active.is_empty() && Instant::now() < until {
        app.events();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(app.active.is_empty());
    assert!(
        app.state.chats[0].error.is_none(),
        "{:?}",
        app.state.chats[0].error
    );
    assert_eq!(
        app.state.chats[0].messages.last().unwrap().content,
        "received"
    );
    let packets = server.join().unwrap();
    assert_eq!(packets.len(), 1);
    let body: Value = serde_json::from_str(packets[0].split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(
        body["messages"].as_array().unwrap().last().unwrap()["content"],
        "/analyze inspect this material"
    );
    for retired in [
        "create_agent",
        "read_agent",
        "update_agent",
        "get_plan",
        "update_plan",
        "archived-role-sentinel",
        "Discoverable capabilities:",
    ] {
        assert!(!body.to_string().contains(retired), "{retired}");
    }
    // The latest earlier request reaches the model as a plain exchange of text: its
    // reply in full, but never a replayed tool turn.
    let messages = body["messages"].as_array().unwrap();
    assert!(
        messages
            .iter()
            .any(|m| m["role"] == "user" && m["content"] == "previous-user-sentinel"),
        "{body}"
    );
    assert!(
        messages.iter().any(|m| m["role"] == "assistant"
            && m["content"] == "previous-answer-sentinel"
            && m.get("tool_calls")
                .is_none_or(|c| c.as_array().is_some_and(Vec::is_empty))),
        "{body}"
    );
    // There is no second runtime to select: no structured-output contract is sent.
    assert!(body.get("response_format").is_none(), "{body}");
}

#[test]
fn a_read_only_workspace_chat_offers_only_the_tools_that_read() {
    use crate::inference::{
        Api,
        tests::support::{service, set_protocol},
    };
    use std::time::{Duration, Instant};
    let tools_of = |read_only: bool| {
        let root = tempfile::tempdir().unwrap();
        let (endpoint, server) = service(
            "200 OK",
            r#"{"choices":[{"message":{"content":"looked"},"finish_reason":"stop"}]}"#,
            1,
        );
        let mut app = app();
        app.state.settings.base_url = endpoint.base_url.clone();
        set_protocol(&mut app.state.settings, Api::Chat);
        app.state.settings.preferences.read_only = read_only;
        app.state.chats[0].set_workspace(Some(root.path().canonicalize().unwrap()));
        app.start("how does this work?".into());
        let until = Instant::now() + Duration::from_secs(5);
        while !app.active.is_empty() && Instant::now() < until {
            app.events();
            std::thread::sleep(Duration::from_millis(5));
        }
        let packets = server.join().unwrap();
        let body: Value =
            serde_json::from_str(packets[0].split_once("\r\n\r\n").unwrap().1).unwrap();
        let names: Vec<String> = body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|tool| tool["function"]["name"].as_str().map(str::to_owned))
            .collect();
        (
            names,
            body["messages"][0]["content"].as_str().unwrap().to_owned(),
        )
    };
    let (names, system) = tools_of(true);
    for reading in ["read_file", "search_files", "list_directory", "recall"] {
        assert!(
            names.iter().any(|name| name == reading),
            "{reading}: {names:?}"
        );
    }
    for changing in [
        "write_file",
        "edit_file",
        "apply_patch",
        "delete_file",
        "move_path",
        "run_command",
        "start_process",
        "create_skill",
    ] {
        assert!(!names.iter().any(|name| name == changing), "{changing}");
    }
    assert!(system.contains("read-only mode"), "{system}");
    let (names, system) = tools_of(false);
    assert!(names.iter().any(|name| name == "write_file"));
    assert!(!system.contains("read-only mode"));
}

#[test]
fn saving_settings_keeps_a_read_only_chat_s_tools_off_and_the_button_turns_them_on() {
    use crate::inference::{
        Api,
        tests::support::{service, set_protocol},
    };
    use std::time::{Duration, Instant};
    let root = tempfile::tempdir().unwrap();
    let (endpoint, server) = service(
        "200 OK",
        r#"{"choices":[{"message":{"content":"looked"},"finish_reason":"stop"}]}"#,
        1,
    );
    let mut app = app();
    app.state.settings.base_url = endpoint.base_url.clone();
    set_protocol(&mut app.state.settings, Api::Chat);
    app.state.settings.preferences.read_only = true;
    app.state.chats[0].set_workspace(Some(root.path().canonicalize().unwrap()));
    let id = app.state.chats[0].id;
    app.start("how does this work?".into());
    let until = Instant::now() + Duration::from_secs(5);
    while !app.active.is_empty() && Instant::now() < until {
        app.events();
        std::thread::sleep(Duration::from_millis(5));
    }
    server.join().unwrap();
    let offers = |app: &JanusApp, name: &str| {
        app.tool_sessions[&id]
            .definitions()
            .iter()
            .any(|tool| tool["name"] == name)
    };
    assert!(offers(&app, "read_file") && !offers(&app, "write_file"));
    // Any other setting saved meanwhile leaves them off.
    app.settings_draft = app.state.settings.clone();
    app.settings_draft.instructions = "Be brief.".into();
    app.settings_changed_at = Some(Instant::now());
    app.save_settings();
    assert_eq!(app.state.settings.instructions, "Be brief.");
    assert!(!offers(&app, "write_file") && !offers(&app, "run_command"));
    // Turned off, the tools come back at once.
    app.state.settings.preferences.read_only = false;
    app.refresh_tool_groups();
    assert!(offers(&app, "write_file"));
}

#[test]
fn asking_before_commands_reaches_a_reply_already_running() {
    use crate::domain::settings::Approval;
    let mut app = app();
    let root = crate::workspace::fixture();
    app.state.chats[0].set_workspace(Some(root.clone()));
    let id = app.state.chats[0].id;
    let tools = crate::agent::SessionTools::new(crate::workspace::Workspace::open(&root).unwrap());
    tools.set_approval(Approval::Never);
    app.tool_sessions.insert(id, tools.clone());
    assert!(!tools.needs_approval("run_command", None));
    // Set while the agent is running commands, it holds for its next one.
    app.settings_draft = app.state.settings.clone();
    app.settings_draft.approval = Approval::Commands;
    app.settings_changed_at = Some(std::time::Instant::now());
    app.save_settings();
    assert!(tools.needs_approval("run_command", None));
}
