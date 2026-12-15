use super::*;
use crate::domain::execution::{Step, StepKind, StepStatus};

fn running(app: &mut JanusApp) {
    app.state.chats[0].draft.clear();
    app.state.chats[0].begin("Synthetic task".into());
    app.state.chats[0].start_trace(7);
    let (cancel, _cancelled) = oneshot::channel();
    app.active.insert(1, Active::reply(7, cancel));
}

fn visible(output: &egui::FullOutput, label: &str) -> bool {
    output.shapes.iter().any(|shape| matches!(&shape.shape,
        egui::Shape::Text(text) if text.galley.job.text == label
            && shape.clip_rect.intersects(egui::Rect::from_min_size(text.pos, text.galley.size()))
    ))
}

#[test]
fn latest_action_is_visible_at_the_end_of_a_long_streamed_reply() {
    let mut app = app();
    let context = egui::Context::default();
    theme::apply(&context);
    running(&mut app);
    let mut first = Step::new("first".into(), StepKind::Tool, "查看目录".into());
    first.arguments = r#"{"path":"first-directory"}"#.into();
    first.display = Some(
        crate::agent::tools::catalog::behavior("list_directory")
            .unwrap()
            .display("list_directory", &first.arguments),
    );
    first.finish(StepStatus::Completed, "完成");
    (app.emit)(Event::Step {
        chat: 1,
        request: 7,
        step: first.into(),
    });
    (app.emit)(Event::Delta {
        chat: 1,
        request: 7,
        text: "A long paragraph in the current reply.\n\n".repeat(80),
    });
    app.events();
    for _ in 0..30 {
        chat_frame(&mut app, &context, vec![]);
    }
    let mut next = Step::new("next".into(), StepKind::Tool, "读取文件".into());
    next.arguments = r#"{"path":"latest-file.rs"}"#.into();
    next.display = Some(
        crate::agent::tools::catalog::behavior("read_file")
            .unwrap()
            .display("read_file", &next.arguments),
    );
    (app.emit)(Event::Step {
        chat: 1,
        request: 7,
        step: next.into(),
    });
    app.events();
    for _ in 0..30 {
        chat_frame(&mut app, &context, vec![]);
    }
    let output = chat_frame(&mut app, &context, vec![]);
    assert!(
        visible(&output, "latest-file.rs"),
        "the new action follows the long prose at the scroll tail"
    );
    assert!(
        !visible(&output, "first-directory"),
        "the earlier action stays in its earlier position"
    );
}

#[test]
fn early_parts_of_a_reply_being_written_are_not_laid_out_while_far_out_of_view() {
    let mut app = app();
    let context = egui::Context::default();
    context.enable_accesskit();
    theme::apply(&context);
    running(&mut app);
    (app.emit)(Event::Delta {
        chat: 1,
        request: 7,
        text: "FIRST_PART_MARKER\n\n".into(),
    });
    for round in 0..40 {
        let mut step = Step::new(format!("step-{round}"), StepKind::Tool, "读取文件".into());
        step.arguments = format!(r#"{{"path":"file-{round}.rs"}}"#);
        step.finish(StepStatus::Completed, "完成");
        (app.emit)(Event::Step {
            chat: 1,
            request: 7,
            step: step.into(),
        });
        (app.emit)(Event::Delta {
            chat: 1,
            request: 7,
            text: format!("Paragraph after round {round}.\n\n").repeat(3),
        });
    }
    app.events();
    let laid_out = |output: &egui::FullOutput, marker: &str| {
        output
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .any(|(_, node)| {
                [node.label(), node.value()]
                    .into_iter()
                    .flatten()
                    .any(|text| text.contains(marker))
            })
    };
    for _ in 0..5 {
        chat_frame(&mut app, &context, vec![]);
    }
    let output = chat_frame(&mut app, &context, vec![]);
    assert!(
        laid_out(&output, "Paragraph after round 39."),
        "the end of the reply is drawn"
    );
    assert!(
        !laid_out(&output, "FIRST_PART_MARKER"),
        "the start of the reply, far above the view, keeps its measured room instead"
    );
}

#[test]
fn a_request_waiting_for_an_mcp_server_to_start_says_which() {
    let mut app = app();
    let context = egui::Context::default();
    theme::apply(&context);
    let root = crate::workspace::fixture();
    app.state.chats[0].set_workspace(Some(root.clone()));
    running(&mut app);
    let tools = crate::agent::SessionTools::new(crate::workspace::Workspace::open(&root).unwrap());
    let mut server = crate::agent::mcp::tests::fake("slow-to-start");
    // It never answers, as one being downloaded the first time takes a while to.
    server.env.insert("FAKE_SILENT".into(), "1".into());
    tools.set_mcp(&[server]);
    app.tool_sessions.insert(1, tools.clone());
    let output = chat_frame(&mut app, &context, Vec::new());
    assert!(visible(&output, "正在启动请求…"));
    let preparing = std::thread::spawn({
        let tools = tools.clone();
        move || crate::agent::run_request(tools.prepare())
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(1);
    loop {
        let output = chat_frame(&mut app, &context, Vec::new());
        if visible(&output, "正在等待 MCP 服务器 slow-to-start 启动…") {
            // A chat whose tools leave MCP out waits for none.
            tools.set_disabled(&["mcp".to_owned()].into());
            let output = chat_frame(&mut app, &context, Vec::new());
            assert!(visible(&output, "正在启动请求…"));
            tools.set_disabled(&Default::default());
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the wait is not named"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    preparing.join().unwrap().unwrap();
    // Having kept one request waiting for its whole time, it keeps no other waiting.
    let output = chat_frame(&mut app, &context, Vec::new());
    assert!(visible(&output, "正在启动请求…"));
    crate::agent::mcp::stop_root(&tools.mcp_root());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_request_that_goes_without_an_mcp_server_says_why() {
    let mut app = app();
    let context = egui::Context::default();
    theme::apply(&context);
    let root = crate::workspace::fixture();
    app.state.chats[0].set_workspace(Some(root.clone()));
    let tools = crate::agent::SessionTools::new(crate::workspace::Workspace::open(&root).unwrap());
    let mut broken = crate::agent::mcp::tests::fake("broken");
    broken.command = "janus-no-such-program".into();
    tools.set_mcp(&[broken]);
    app.tool_sessions.insert(1, tools.clone());
    let told = |app: &mut JanusApp| {
        app.toast = None;
        let _ = context.run(egui::RawInput::default(), |context| app.toast(context, 1.));
        app.toast.as_ref().map(|toast| toast.message.clone())
    };
    assert_eq!(told(&mut app), None);
    crate::agent::run_request(tools.prepare()).unwrap();
    let message = told(&mut app).expect("the request went without it");
    assert!(
        message.starts_with("这次请求没有用上 MCP 服务器 broken：") && message.contains("设置"),
        "{message}"
    );
    assert_eq!(told(&mut app), None, "told once");
    // The next request goes without it for the same reason: that is not said again.
    crate::agent::run_request(tools.prepare()).unwrap();
    assert_eq!(told(&mut app), None);
    // Told of twice, a server is named once, with the latest reason.
    let said = |told: &[(&str, &str)]| {
        let told: Vec<(String, String)> = told
            .iter()
            .map(|(server, why)| (server.to_string(), why.to_string()))
            .collect();
        crate::app::view::went_without(&told).unwrap()
    };
    assert_eq!(
        said(&[("a", "服务器仍在启动"), ("a", "找不到命令 npx")]),
        "这次请求没有用上 MCP 服务器 a：找不到命令 npx。可在设置 → 工作区与工具中查看"
    );
    assert_eq!(
        said(&[("a", "x"), ("b", "y"), ("a", "z")]),
        "这次请求没有用上 MCP 服务器 a、b，原因见设置 → 工作区与工具"
    );
    // A model that takes no tools goes without all of them, whatever the servers did.
    crate::agent::mcp::went_without_tools(&tools.mcp_root(), "模型 m 不支持调用工具".into());
    assert_eq!(
        told(&mut app).as_deref(),
        Some("这次请求没有用上 MCP 工具：模型 m 不支持调用工具。")
    );
    crate::agent::mcp::stop_root(&tools.mcp_root());
    let _ = std::fs::remove_dir_all(&root);
}
