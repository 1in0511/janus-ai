use super::*;

#[test]
fn workspace_alone_controls_tools_without_a_mode_selector() {
    let mut app = app();
    let directory = attach_store(&mut app);
    let root = crate::workspace::fixture();
    assert!(
        crate::workspace::Workspace::restore(app.state.chats[0].workspace.as_deref())
            .unwrap()
            .is_none()
    );
    app.state.chats[0].workspace = Some(root.join("missing"));
    app.state.chats[0].draft = "keep this draft".into();
    app.start("keep this draft".into());
    assert!(app.active.is_empty());
    assert!(app.state.chats[0].messages.is_empty());
    assert_eq!(app.state.chats[0].draft, "keep this draft");
    assert!(app.toast.as_ref().unwrap().error);

    let project = root.join("Project");
    std::fs::create_dir(&project).unwrap();
    app.change_workspace(Some(&project));
    assert_eq!(
        crate::workspace::Workspace::restore(app.state.chats[0].workspace.as_deref())
            .unwrap()
            .unwrap()
            .root,
        project
    );
    assert_eq!(
        app.store.as_ref().unwrap().load().unwrap().chats[0].workspace,
        Some(project.clone())
    );
    let context = egui::Context::default();
    egui_extras::install_image_loaders(&context);
    theme::apply(&context);
    chat_frame(&mut app, &context, vec![]);
    let output = chat_frame(&mut app, &context, vec![]);
    let bounds = |output: &egui::FullOutput, label: &str| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == label => {
                    Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing control {label}"))
    };
    let folder = bounds(&output, "Project");
    let model = bounds(&output, "original-model");
    assert!(folder.right() < model.left());
    assert!(model.right() < 900.);
    assert!(bounds(&output, "设置").right() <= theme::SIDEBAR_WIDTH);
    assert!(output.shapes.iter().all(|shape| !matches!(&shape.shape,
        egui::Shape::Text(text) if text.galley.job.text == "Agent")));
    assert!(output.shapes.iter().all(|shape| !matches!(&shape.shape,
        egui::Shape::Text(text) if text.pos.x >= theme::SIDEBAR_WIDTH
            && matches!(text.galley.job.text.as_str(), "Chat" | "Agent"))));
    app.new_chat();
    let new_index = app.current_index().unwrap();
    assert!(app.state.chats[new_index].workspace.is_none());
    assert!(
        crate::workspace::Workspace::restore(app.state.chats[new_index].workspace.as_deref())
            .unwrap()
            .is_none()
    );
    app.state.selected = Some(1);
    let (cancel, _cancelled) = oneshot::channel();
    app.active.insert(1, Active::reply(1, cancel));
    app.change_workspace(None);
    assert_eq!(app.state.chats[0].workspace, Some(project));
    app.stop(1);
    app.change_workspace(None);
    assert!(app.state.chats[0].workspace.is_none());
    assert!(
        crate::workspace::Workspace::restore(app.state.chats[0].workspace.as_deref())
            .unwrap()
            .is_none()
    );
    let saved = app.store.as_ref().unwrap().load().unwrap();
    assert!(saved.chats[0].workspace.is_none());
    assert!(
        crate::workspace::Workspace::restore(saved.chats[0].workspace.as_deref())
            .unwrap()
            .is_none()
    );
    std::fs::remove_dir_all(directory).unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn execution_steps_remain_visible_after_stop_and_reload_and_reset_on_edit() {
    use crate::{
        agent::Reporter,
        domain::execution::StepStatus,
        inference::{ToolCall, Turn, TurnProgress},
    };
    let mut app = app();
    let directory = attach_store(&mut app);
    app.state.chats[0].begin("Create an SVG".into());
    app.state.chats[0].start_trace(7);
    let (cancel, _cancelled) = oneshot::channel();
    app.active.insert(1, Active::reply(7, cancel));
    let emit = app.emit.clone();
    let mut reporter = Reporter::new(move |step| {
        emit(Event::Step {
            chat: 1,
            request: 7,
            step,
        })
    });
    let call = ToolCall {
        id: "svg-1".into(),
        name: "write_file".into(),
        arguments: r#"{"path":"icon.svg","content":"<svg></svg>"}"#.into(),
        ..Default::default()
    };
    reporter.model_started(1);
    reporter.progress(TurnProgress::ToolPreparing(call.clone()));
    reporter.model_finished(Ok(&Turn {
        calls: vec![call.clone()],
        ..Default::default()
    }));
    reporter.tool_started(&call);
    reporter.tool_finished(
        &call,
        r#"{"path":"icon.svg","written_bytes":11}"#,
        Some(crate::domain::changes::FileChange {
            path: "icon.svg".into(),
            before: Some("<svg/>".into()),
            after: "<svg></svg>".into(),
        }),
    );
    reporter.model_started(2);
    app.events();
    assert_eq!(app.state.chats[0].traces[0].steps.len(), 3);
    app.stop(1);
    let steps = &app.state.chats[0].traces[0].steps;
    assert_eq!(steps[1].status, StepStatus::Completed);
    assert_eq!(steps[2].status, StepStatus::Stopped);
    assert_eq!(app.state.chats[0].messages.len(), 2);
    let mut stale = steps[2].clone();
    stale.status = StepStatus::Running;
    (app.emit)(Event::Step {
        chat: 1,
        request: 7,
        step: stale.into(),
    });
    app.events();
    assert_eq!(
        app.state.chats[0].traces[0].steps[2].status,
        StepStatus::Stopped
    );
    app.save_state().unwrap();
    app.state = app.store.as_ref().unwrap().load().unwrap();
    let change = app.state.chats[0].traces[0].steps[1]
        .change
        .as_ref()
        .unwrap();
    assert_eq!(change.before.as_deref(), Some("<svg/>"));
    assert_eq!(change.after, "<svg></svg>");
    let context = egui::Context::default();
    egui_extras::install_image_loaders(&context);
    theme::apply(&context);
    chat_frame(&mut app, &context, vec![]);
    let output = chat_frame(&mut app, &context, vec![]);
    let labels: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.job.text.as_str()),
            _ => None,
        })
        .collect();
    assert!(labels.contains(&"写入 1 行"));
    assert!(labels.contains(&"icon.svg"));
    // A single call is a line of its own, which ends with the lines it changed.
    assert!(labels.contains(&"+1−1"));
    assert!(!labels.iter().any(|label| label.contains("工具调用")));
    assert!(!labels.iter().any(|label| label.contains("模型响应")));
    assert!(labels.contains(&"已停止"));
    let position = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == "写入 1 行" => {
                Some(text.pos + text.galley.size() / 2.)
            }
            _ => None,
        })
        .unwrap();
    chat_frame(
        &mut app,
        &context,
        vec![
            egui::Event::PointerMoved(position),
            egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    let mut expanded = chat_frame(&mut app, &context, vec![]);
    for _ in 0..24 {
        expanded = chat_frame(&mut app, &context, vec![]);
    }
    assert!(expanded.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text.contains("已写入 11 字节"))));
    let completed = app.state.chats[0].traces[0].steps[1].clone();
    app.state.chats[0]
        .restart_from(0, "Change the SVG")
        .unwrap();
    let context = app.state.chats[0].context();
    assert!(app.state.chats[0].traces.is_empty());
    assert!(
        !serde_json::to_string(&context)
            .unwrap()
            .contains("written_bytes")
    );
    (app.emit)(Event::Step {
        chat: 1,
        request: 7,
        step: completed.into(),
    });
    app.events();
    assert!(app.state.chats[0].traces.is_empty());
    assert!(
        app.state.chats[0]
            .messages
            .iter()
            .all(|message| message.role != Role::Assistant || message.content.is_empty())
    );
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn a_folder_named_on_the_command_line_opens_in_a_workspace_chat_of_its_own() {
    let mut app = app();
    let root = crate::workspace::fixture();
    let project = root.join("Project");
    std::fs::create_dir(&project).unwrap();
    let project = std::fs::canonicalize(&project).unwrap();
    // The chat being written in keeps its draft and has no workspace given to it.
    app.open_folder(&project);
    assert_eq!(app.state.chats.len(), 2);
    assert_eq!(app.state.chats[0].draft, "保留的对话草稿");
    assert!(app.state.chats[0].workspace.is_none());
    let opened = app.state.selected.unwrap();
    assert_ne!(opened, 1);
    assert_eq!(
        app.state.chats[1].workspace.as_deref(),
        Some(project.as_path())
    );
    // Asked again, the chat already waiting there is the one shown.
    app.select_chat(1);
    app.open_folder(&project);
    assert_eq!(app.state.chats.len(), 2);
    assert_eq!(app.state.selected, Some(opened));
    // A folder that is not there is said so, and nothing opens.
    app.open_folder(&root.join("missing"));
    assert_eq!(app.state.chats.len(), 2);
    assert!(app.toast.as_ref().unwrap().error);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_folder_asked_for_while_a_dialog_is_open_waits_for_it_to_close() {
    let mut app = app();
    let data = crate::workspace::fixture();
    let project = data.join("Project");
    std::fs::create_dir(&project).unwrap();
    let context = egui::Context::default();
    app.folders = Some(crate::platform::open_folder::Inbox::listen(
        data.clone(),
        context.clone(),
    ));
    crate::platform::open_folder::send(&data, &project).unwrap();
    // Renaming chat 1: what the dialog does belongs to the chat shown.
    app.rename = Some((1, "新名字".into()));
    app.open_asked_folders(&context);
    assert_eq!(app.state.selected, Some(1));
    assert_eq!(app.state.chats.len(), 1);
    app.rename = None;
    app.open_asked_folders(&context);
    assert_eq!(app.state.chats.len(), 2);
    assert_ne!(app.state.selected, Some(1));
    assert_eq!(
        app.state.chats[1].workspace.as_deref(),
        Some(std::fs::canonicalize(&project).unwrap().as_path())
    );
    app.folders = None;
    std::fs::remove_dir_all(data).unwrap();
}

/// What a command printed beyond the room of its result, kept in the chat's own folder.
#[cfg(unix)]
#[test]
fn a_long_output_stays_with_its_chat_and_goes_with_a_branch_of_it() {
    use crate::{
        domain::execution::StepKind,
        inference::{
            Api,
            tests::support::{scripted_service, set_protocol},
        },
        workspace::outputs,
    };
    use serde_json::json;
    let call = json!({"id":"call-1","type":"function","function":{
        "name":"run_command","arguments":json!({"command":"seq 20000"}).to_string()}});
    let reply = |message: serde_json::Value| {
        json!({"choices":[{"message":message,"finish_reason":"stop"}]}).to_string()
    };
    let (called, answer) = (
        reply(json!({"tool_calls":[call]})),
        reply(json!({"content":"Counted."})),
    );
    let (endpoint, server) = scripted_service(vec![
        ("200 OK", "application/json", &called),
        ("200 OK", "application/json", &answer),
    ]);
    let mut app = app();
    let directory = attach_store(&mut app);
    app.state.settings.base_url = endpoint.base_url.clone();
    set_protocol(&mut app.state.settings, Api::Chat);
    let root = crate::workspace::fixture();
    app.state.chats[0].workspace = Some(root.clone());
    app.start("Count".into());
    let until = Instant::now() + Duration::from_secs(20);
    while !app.active.is_empty() && Instant::now() < until {
        app.events();
        std::thread::sleep(Duration::from_millis(5));
    }
    server.join().unwrap();
    let steps = &app.state.chats[0].traces[0].steps;
    let command = steps.iter().find(|step| step.kind == StepKind::Tool);
    let named = outputs::named(&command.unwrap().output);
    let [(stream, name)] = named.as_slice() else {
        panic!("{steps:?}")
    };
    assert_eq!(*stream, "stdout");
    let kept = |app: &JanusApp, chat: u64| {
        let folder = app.store.as_ref().unwrap().output_directory(chat);
        outputs::Output::open(Some(&folder), name).map(|output| output.bytes)
    };
    let printed = (1..=20_000).map(|n| format!("{n}\n").len() as u64).sum();
    assert_eq!(kept(&app, 1), Ok(printed));
    assert!(app.branch_chat(1, 1));
    let branch = app.state.selected.unwrap();
    assert_ne!(branch, 1);
    assert_eq!(kept(&app, branch), Ok(printed));
    app.tool_sessions[&1].shutdown();
    std::fs::remove_dir_all(root).unwrap();
    std::fs::remove_dir_all(directory).unwrap();
}
