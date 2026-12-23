use super::*;

#[test]
fn settings_page_has_no_save_or_cancel_actions_at_supported_window_heights() {
    for height in [608., 650.] {
        let mut app = app();
        crate::inference::tests::support::set_protocol(
            &mut app.state.settings,
            crate::inference::Api::Native,
        );
        let context = egui::Context::default();
        egui_extras::install_image_loaders(&context);
        #[cfg(target_os = "macos")]
        crate::platform::macos::apply_system_fonts(&context).unwrap();
        theme::apply(&context);
        app.open_settings();
        let output = context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., height),
                )),
                ..Default::default()
            },
            |context| {
                app.header(context, 1.);
                app.sidebar(context, 1.);
                app.settings_page(context);
            },
        );
        let text_position = |label| {
            output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == label => Some(text.pos),
                _ => None,
            })
        };
        assert!(text_position("保存").is_none());
        assert!(text_position("取消").is_none());
        let address = text_position("API 根地址").expect("settings in the main content area");
        assert!(address.x >= 216. && address.y > 52.);
        assert!(text_position("测试连接").is_some());
        assert!(text_position("模型名称").is_none());
        assert!(text_position("获取模型列表").is_none());
    }
}

#[test]
#[ignore = "synthetic conversation switching benchmark"]
fn long_conversation_switch_benchmark() {
    let mut app = app();
    let context = egui::Context::default();
    theme::apply(&context);
    let text = format!(
        "## Synthetic reply\n\n{}\n\n```rust\n{}\n```",
        "A paragraph with **bold**, `code` and a [link](https://example.com).\n\n".repeat(8),
        "let value = 42;\n".repeat(30)
    );
    for _ in 0..200 {
        app.state.chats[0].begin("Synthetic question".into());
        app.state.chats[0].messages.last_mut().unwrap().content = text.clone();
    }
    let start = Instant::now();
    chat_frame(&mut app, &context, vec![]);
    let cold = start.elapsed();
    app.state.chats.push(Chat::new(2));
    app.select_chat(2);
    chat_frame(&mut app, &context, vec![]);
    app.select_chat(1);
    let start = Instant::now();
    chat_frame(&mut app, &context, vec![]);
    eprintln!("400 messages: cold={cold:?}, switch={:?}", start.elapsed());
}

#[test]
#[ignore = "synthetic benchmark of a chat at work for hours"]
fn long_run_benchmark() {
    use crate::domain::execution::{Step, StepKind, StepStatus};
    let mut app = app();
    let context = egui::Context::default();
    theme::apply(&context);
    let source = "    let value = compute(&input)?; // as before\n".repeat(80);
    // Three finished requests and one still running, with two hundred rounds each.
    for request in 0..4 {
        let chat = &mut app.state.chats[0];
        chat.begin(format!("Synthetic request {request}"));
        let mut text = String::new();
        let mut steps = Vec::new();
        for round in 0..200 {
            let mut thought = Step::new(
                format!("model-{request}-{round}"),
                StepKind::Model,
                "模型已完成回复".into(),
            );
            thought.text_offset = Some(text.len());
            thought.thinking = "The parser drops the sign before it reads the number. ".repeat(12);
            thought.finish_thinking();
            thought.finish(StepStatus::Completed, "");
            steps.push(thought);
            // Every fourth round says what comes next, the others only work.
            if round % 4 == 0 {
                text.push_str(&format!(
                    "Round {round}: I'll look at `src/parse.rs` and **fix** the sign.\n\n"
                ));
            }
            for (call, name) in ["read_file", "search_files", "run_command"]
                .iter()
                .enumerate()
            {
                let arguments = match *name {
                    "read_file" => serde_json::json!({"path": format!("src/module_{round}.rs")}),
                    "search_files" => serde_json::json!({"pattern": format!("fn round_{round}")}),
                    _ => serde_json::json!({"command": format!("cargo test round_{round}")}),
                };
                let mut step = Step::new(
                    format!("call-{request}-{round}-{call}"),
                    StepKind::Tool,
                    (*name).into(),
                );
                step.text_offset = Some(text.len());
                step.arguments = arguments.to_string();
                step.output = serde_json::json!({"content": source, "exit_code": 0}).to_string();
                let behavior = crate::agent::tools::catalog::behavior(name).unwrap();
                step.display = Some(behavior.display(name, &step.arguments));
                step.finish(StepStatus::Completed, "");
                steps.push(step);
            }
        }
        let position = chat.messages.len() - 1;
        chat.messages[position].content = text;
        chat.traces.retain(|trace| trace.message != position);
        chat.traces.push(crate::domain::execution::Trace {
            message: position,
            request,
            steps,
        });
        chat.touch();
    }
    let mut mean = |app: &mut JanusApp, name: &str, events: &dyn Fn() -> Vec<egui::Event>| {
        let first = Instant::now();
        let given = events();
        app.events();
        chat_frame(app, &context, given);
        let first = first.elapsed();
        let start = Instant::now();
        for _ in 0..20 {
            let given = events();
            app.events();
            chat_frame(app, &context, given);
        }
        eprintln!(
            "{name}: first {first:.1?}, then {:.1?} a frame",
            start.elapsed() / 20
        );
    };
    mean(&mut app, "at the end", &Vec::new);
    // The last request goes on: text arrives before every frame.
    let (cancel, _cancelled) = oneshot::channel();
    app.active.insert(1, Active::reply(3, cancel));
    let emit = app.emit.clone();
    let delta = move || {
        emit(Event::Delta {
            chat: 1,
            request: 3,
            text: "One more word. ".into(),
        });
        Vec::new()
    };
    mean(&mut app, "while text arrives", &delta);
    let wheel = |by: f32| {
        move || {
            vec![
                egui::Event::PointerMoved(egui::pos2(450., 300.)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Page,
                    delta: egui::vec2(0., by),
                    modifiers: Modifiers::NONE,
                },
            ]
        }
    };
    mean(&mut app, "scrolling up", &wheel(2.));
    mean(&mut app, "at rest further up", &Vec::new);
}

/// Text that overlaps other text, runs past the window or is cut off at the side of
/// its area, which is how a longer translation breaks a layout drawn for the other
/// language. Text cut off at the top or bottom is a scroll area's and is fine.
fn crowded_text(output: &egui::FullOutput, size: egui::Vec2) -> Vec<String> {
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size).expand(0.5);
    let mut problems = Vec::new();
    let mut texts: Vec<(egui::Rect, &str)> = Vec::new();
    for clipped in &output.shapes {
        let egui::Shape::Text(text) = &clipped.shape else {
            continue;
        };
        let label = text.galley.job.text.as_str();
        let whole = text.galley.rect.translate(text.pos.to_vec2());
        let shown = whole.intersect(clipped.clip_rect);
        if label.trim().is_empty() || !shown.is_positive() {
            continue;
        }
        if whole.min.x < clipped.clip_rect.min.x - 0.5
            || whole.max.x > clipped.clip_rect.max.x + 0.5
        {
            problems.push(format!("{label:?} is cut off at {whole:?}"));
        }
        if !window.contains_rect(shown) {
            problems.push(format!("{label:?} runs past the window at {shown:?}"));
        }
        texts.push((shown, label));
    }
    for (index, (rect, text)) in texts.iter().enumerate() {
        for (other, other_text) in &texts[index + 1..] {
            let overlap = rect.intersect(*other);
            if overlap.is_positive() && overlap.area() > 4. {
                problems.push(format!("{text:?} overlaps {other_text:?}"));
            }
        }
    }
    problems
}

fn settings_frame(
    app: &mut JanusApp,
    context: &egui::Context,
    events: Vec<egui::Event>,
    size: egui::Vec2,
) -> egui::FullOutput {
    context.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            events,
            time: Some(context.input(|input| input.time) + 1. / 60.),
            ..Default::default()
        },
        |context| {
            app.header(context, 1.);
            app.sidebar(context, 1.);
            app.settings_page(context);
        },
    )
}

fn click_text(output: &egui::FullOutput, label: &str) -> Vec<egui::Event> {
    let pos = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == label => {
                Some(text.pos + text.galley.size() / 2.)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing {label}"));
    let press = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    vec![egui::Event::PointerMoved(pos), press(true), press(false)]
}

#[test]
fn every_page_fits_the_narrowest_window_in_chinese_and_english() {
    // As narrow as the window goes, and tall enough that no page needs to scroll.
    let size = egui::vec2(900., 3000.);
    for english in [false, true] {
        crate::i18n::english_on_this_thread(english);
        let mut app = app();
        app.state.chats[0].draft.clear();
        // The composer then also names the chat's instructions.
        app.state.chats[0].instructions = "Answer as a ship's cook.".into();
        // General settings then list a saved prompt.
        app.state.settings.prompts = vec![crate::domain::settings::SavedPrompt {
            name: "translate into plain English for a wide audience".into(),
            prompt: "Translate the following into plain English: {{input}}".into(),
        }];
        app.state.chats.push(Chat::new(2));
        app.state.chats[1].title = "An earlier chat with a long title about refactoring".into();
        let context = egui::Context::default();
        egui_extras::install_image_loaders(&context);
        #[cfg(target_os = "macos")]
        crate::platform::macos::apply_system_fonts(&context).unwrap();
        theme::apply(&context);
        let mut problems = Vec::new();
        // The first start: an empty chat and no service yet.
        let mut first = super::app();
        first.state.settings.base_url.clear();
        first.state.chats[0].draft.clear();
        let mut output = None;
        for _ in 0..3 {
            output = Some(context.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                },
                |context| first.draw(context),
            ));
        }
        problems.extend(
            crowded_text(&output.unwrap(), size)
                .into_iter()
                .map(|p| format!("welcome: {p}")),
        );
        // The same, with Ollama found on this computer.
        first.local_server = Some((crate::domain::settings::LocalServer::Ollama, 12));
        let mut output = None;
        for _ in 0..3 {
            output = Some(context.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                },
                |context| first.draw(context),
            ));
        }
        problems.extend(
            crowded_text(&output.unwrap(), size)
                .into_iter()
                .map(|p| format!("welcome with Ollama: {p}")),
        );
        // The same, with a provider's key in the environment.
        first.environment_key = Some((
            crate::domain::settings::Provider::OpenRouter,
            "OPENROUTER_API_KEY",
        ));
        let mut output = None;
        for _ in 0..3 {
            output = Some(context.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                },
                |context| first.draw(context),
            ));
        }
        problems.extend(
            crowded_text(&output.unwrap(), size)
                .into_iter()
                .map(|p| format!("welcome with a key in the environment: {p}")),
        );
        // With a service: the folders other chats worked in, and what to ask for in one.
        let folder = crate::workspace::fixture();
        for chosen in [false, true] {
            let mut ready = super::app();
            ready.state.chats[0].draft.clear();
            if chosen {
                ready.state.chats[0].set_workspace(Some(folder.clone()));
            } else {
                ready.state.chats.push(Chat::new(2));
                ready.state.chats[1].set_workspace(Some(folder.clone()));
            }
            let mut output = None;
            for _ in 0..3 {
                output = Some(context.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                        ..Default::default()
                    },
                    |context| ready.draw(context),
                ));
            }
            let what = if chosen { "tasks" } else { "folders" };
            problems.extend(
                crowded_text(&output.unwrap(), size)
                    .into_iter()
                    .map(|p| format!("welcome with {what}: {p}")),
            );
        }
        std::fs::remove_dir_all(folder).unwrap();

        // A running request with finished tool steps and part of a reply.
        app.state.chats[0].begin("Refactor the parser and run the tests".into());
        app.state.chats[0].start_trace(7);
        let (cancel, _cancelled) = oneshot::channel();
        app.active.insert(1, Active::reply(7, cancel));
        for (id, tool, arguments) in [
            ("read", "read_file", r#"{"path":"src/parser.rs"}"#),
            (
                "edit",
                "edit_file",
                r#"{"path":"src/parser.rs","old_text":"a","new_text":"b"}"#,
            ),
            ("test", "run_command", r#"{"command":"cargo test"}"#),
        ] {
            let behavior = crate::agent::tools::catalog::behavior(tool).unwrap();
            let mut step = crate::domain::execution::Step::new(
                id.into(),
                crate::domain::execution::StepKind::Tool,
                behavior.label.clone(),
            );
            step.arguments = arguments.into();
            step.display = Some(behavior.display(tool, &step.arguments));
            step.finish(
                crate::domain::execution::StepStatus::Completed,
                t!("完成", "Done"),
            );
            (app.emit)(Event::Step {
                chat: 1,
                request: 7,
                step: step.into(),
            });
        }
        (app.emit)(Event::Delta {
            chat: 1,
            request: 7,
            text: "The parser now reads each token once.".into(),
        });
        app.events();
        let mut output = chat_frame_at_size(&mut app, &context, Vec::new(), size);
        for _ in 0..2 {
            output = chat_frame_at_size(&mut app, &context, Vec::new(), size);
        }
        let shown: Vec<&str> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.job.text.as_str()),
                _ => None,
            })
            .collect();
        for expected in [
            "The parser now reads each token once.",
            t!("读取文件", "Read file"),
        ] {
            assert!(
                shown.iter().any(|text| text.contains(expected)),
                "{expected:?} is not drawn: {shown:?}"
            );
        }
        problems.extend(
            crowded_text(&output, size)
                .into_iter()
                .map(|p| format!("chat: {p}")),
        );
        // A message waiting for that reply, with the read-only switch beside it.
        app.state.chats[0].draft = "Then update the changelog".into();
        app.state.chats[0].workspace = Some(std::path::PathBuf::from("/tmp/project"));
        app.state.settings.preferences.read_only = true;
        app.send_after.insert(1);
        for _ in 0..3 {
            output = chat_frame_at_size(&mut app, &context, Vec::new(), size);
        }
        assert!(
            output.shapes.iter().any(|shape| matches!(&shape.shape,
                egui::Shape::Text(text) if text.galley.job.text == t!("回复后发送", "Send after reply"))),
            "the waiting message is marked"
        );
        problems.extend(
            crowded_text(&output, size)
                .into_iter()
                .map(|p| format!("chat with a waiting message: {p}")),
        );

        app.open_settings();
        let mut output = settings_frame(&mut app, &context, Vec::new(), size);
        for _ in 0..2 {
            output = settings_frame(&mut app, &context, Vec::new(), size);
        }
        for tab in [
            t!("模型服务", "Model services"),
            t!("通用", "General"),
            t!("工作区与工具", "Workspace and tools"),
            t!("数据", "Data"),
            t!("关于", "About"),
        ] {
            output = settings_frame(&mut app, &context, click_text(&output, tab), size);
            for _ in 0..2 {
                output = settings_frame(&mut app, &context, Vec::new(), size);
            }
            problems.extend(
                crowded_text(&output, size)
                    .into_iter()
                    .map(|p| format!("settings {tab}: {p}")),
            );
        }
        assert!(
            problems.is_empty(),
            "english: {english}\n{}",
            problems.join("\n")
        );
    }
}

#[test]
fn a_first_start_without_a_service_points_to_adding_one() {
    let mut app = app();
    app.state.settings.base_url.clear();
    app.state.chats[0].draft.clear();
    let context = egui::Context::default();
    theme::apply(&context);
    let frame = |app: &mut JanusApp, events| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                events,
                time: Some(context.input(|input| input.time) + 1. / 60.),
                ..Default::default()
            },
            |context| app.draw(context),
        )
    };
    frame(&mut app, Vec::new());
    let output = frame(&mut app, Vec::new());
    let events = click_text(&output, "全部服务…");
    frame(&mut app, events);
    assert!(
        app.page == Page::Settings,
        "the welcome page leads to settings"
    );

    // Sending without a service also leads there, and nothing is sent.
    app.page = Page::Chat;
    app.start("Hello".into());
    assert!(app.page == Page::Settings);
    assert!(app.state.chats[0].messages.is_empty());
    assert!(app.toast.is_some());

    // Once a service can be used, the welcome page no longer asks.
    app.state.settings.base_url = "https://api.example.com/v1".into();
    app.page = Page::Chat;
    frame(&mut app, Vec::new());
    let output = frame(&mut app, Vec::new());
    assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape,
        egui::Shape::Text(text) if text.galley.job.text == "全部服务…")));
}

#[test]
#[ignore = "synthetic many-chats benchmark"]
fn many_chats_benchmark() {
    let mut app = app();
    let context = egui::Context::default();
    theme::apply(&context);
    let paragraph = "A reply paragraph about some topic, with words and more words. ".repeat(18);
    let now = crate::domain::now();
    for id in 2..3002u64 {
        let mut chat = Chat::new(id);
        chat.title = format!("Chat number {id}");
        for turn in 0..15 {
            chat.messages.push(crate::domain::Message::text(
                crate::domain::Role::User,
                format!("Question {turn} in chat {id}"),
            ));
            chat.messages.push(crate::domain::Message::text(
                crate::domain::Role::Assistant,
                paragraph.clone(),
            ));
        }
        chat.updated_at = now - id * 3600;
        app.state.chats.push(chat);
    }
    let bytes: usize = app
        .state
        .chats
        .iter()
        .flat_map(|chat| &chat.messages)
        .map(|message| message.content.len())
        .sum();
    eprintln!(
        "{} chats, {} MiB of text",
        app.state.chats.len(),
        bytes >> 20
    );
    let start = Instant::now();
    chat_frame(&mut app, &context, vec![]);
    eprintln!("first frame: {:?}", start.elapsed());
    let start = Instant::now();
    chat_frame(&mut app, &context, vec![]);
    eprintln!("next frame: {:?}", start.elapsed());
    for query in ["z", "zq", "zqx"] {
        app.search = query.into();
        let start = Instant::now();
        chat_frame(&mut app, &context, vec![]);
        eprintln!("search {query:?}: {:?}", start.elapsed());
    }
    app.search.clear();
    let directory = std::env::temp_dir().join(format!("janus-many-chats-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    let store = crate::storage::Store::new(directory.join("state.sqlite3"));
    let start = Instant::now();
    store.save(&app.state).unwrap();
    eprintln!("first save: {:?}", start.elapsed());
    app.state.chats[5].draft = "changed".into();
    let start = Instant::now();
    store.save(&app.state).unwrap();
    eprintln!("save of one change: {:?}", start.elapsed());
    let start = Instant::now();
    let loaded = store.load().unwrap();
    eprintln!("load: {:?} ({} chats)", start.elapsed(), loaded.chats.len());
    std::fs::remove_dir_all(&directory).unwrap();
}
