use super::*;
use crate::{
    agent::SessionTools,
    domain::question::{QuestionPrompt, QuestionReply},
    workspace::Workspace,
};
use serde_json::json;

fn prompt() -> QuestionPrompt {
    serde_json::from_value(json!({"questions":[{"id":"lang","question":"Choose a language","options":["Rust","Python"]}]})).unwrap()
}

fn click(output: &egui::FullOutput, label: &str) -> Vec<egui::Event> {
    let pos = output
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.job.text == label => {
                Some(t.pos + t.galley.size() / 2.)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing {label}"));
    vec![
        egui::Event::PointerMoved(pos),
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        },
    ]
}

#[test]
fn question_ui_requires_an_explicit_choice_and_routes_the_answer_to_its_request() {
    let mut app = app();
    let root = crate::workspace::fixture();
    app.state.chats[0].set_workspace(Some(root.clone()));
    app.state.chats[0].begin("Choose".into());
    app.state.chats[0].start_trace(1);
    let tools = SessionTools::new(Workspace::open(&root).unwrap());
    app.tool_sessions.insert(1, tools.clone());
    let (cancel, _cancelled) = oneshot::channel();
    app.active.insert(1, Active::reply(1, cancel));
    let context = egui::Context::default();
    egui_extras::install_image_loaders(&context);
    theme::apply(&context);
    app.focus_input = true;
    chat_frame(&mut app, &context, vec![]);
    assert!(context.memory(|memory| memory.focused().is_some()));
    let draft = app.state.chats[0].draft.clone();
    let (reply, mut receiver) = oneshot::channel();
    (app.emit)(Event::Question {
        chat: 1,
        request: 1,
        session: tools.id(),
        prompt: prompt(),
        reply,
    });
    app.events();
    assert!(app.questions[&1].form.answers[0].selected.is_empty());
    let mut output = chat_frame(
        &mut app,
        &context,
        vec![egui::Event::Text("wrong input".into())],
    );
    assert_eq!(app.state.chats[0].draft, draft);
    for _ in 0..20 {
        output = chat_frame(&mut app, &context, vec![]);
    }
    let output = chat_frame(&mut app, &context, click(&output, "提交回答"));
    assert!(app.questions.contains_key(&1));
    assert!(receiver.try_recv().is_err());
    chat_frame(&mut app, &context, click(&output, "Rust"));
    assert_eq!(app.questions[&1].form.answers[0].selected, vec!["Rust"]);
    app.state.chats.push(Chat::new(2));
    app.select_chat(2);
    let other_chat = chat_frame(&mut app, &context, vec![]);
    assert!(!other_chat.shapes.iter().any(|shape| matches!(&shape.shape,
        egui::Shape::Text(text) if text.galley.job.text == "需要你的回答")));
    app.select_chat(1);
    assert_eq!(app.questions[&1].form.answers[0].selected, vec!["Rust"]);
    let output = chat_frame(&mut app, &context, vec![]);
    chat_frame(&mut app, &context, click(&output, "提交回答"));
    assert!(!app.questions.contains_key(&1));
    assert_eq!(
        receiver.try_recv().unwrap().answers[0].selected,
        vec!["Rust"]
    );
    let (reply, mut stale) = oneshot::channel();
    (app.emit)(Event::Question {
        chat: 1,
        request: 0,
        session: tools.id(),
        prompt: prompt(),
        reply,
    });
    app.events();
    assert!(matches!(
        stale.try_recv(),
        Err(oneshot::error::TryRecvError::Closed)
    ));
    assert!(app.questions.is_empty());
    let (reply, mut skipped) = oneshot::channel();
    (app.emit)(Event::Question {
        chat: 1,
        request: 1,
        session: tools.id(),
        prompt: prompt(),
        reply,
    });
    app.events();
    assert!(app.questions[&1].form.answers[0].selected.is_empty());
    let mut output = chat_frame(&mut app, &context, vec![]);
    for _ in 0..20 {
        output = chat_frame(&mut app, &context, vec![]);
    }
    chat_frame(&mut app, &context, click(&output, "跳过问题"));
    assert!(skipped.try_recv().unwrap().skipped);
    assert!(app.questions.is_empty());
    app.stop(1);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn question_validation_rejects_missing_answers() {
    let prompt = prompt();
    assert!(prompt.validate_reply(&QuestionReply::default()).is_err());
    assert!(
        prompt
            .validate_reply(&QuestionReply {
                skipped: true,
                ..Default::default()
            })
            .is_ok()
    );
    let duplicate: QuestionPrompt = serde_json::from_value(
        json!({"questions":[{"id":"same","question":"first"},{"id":"same","question":"second"}]}),
    )
    .unwrap();
    assert!(duplicate.validate().is_err());
}

#[test]
fn a_search_left_in_the_sidebar_reads_again_only_the_chats_that_changed() {
    let mut app = app();
    let mut streaming = Chat::new(2);
    streaming
        .messages
        .push(Message::text(Role::User, "Explain"));
    streaming
        .messages
        .push(Message::text(Role::Assistant, "Working"));
    let mut found = Chat::new(3);
    found
        .messages
        .push(Message::text(Role::User, "the kyoto trip"));
    app.state.chats.extend([streaming, found]);
    app.search = "kyoto".into();
    assert_eq!(*app.search_matches().unwrap(), [3]);
    // Chat 3's text changes behind its revision, standing in for a count of the chats
    // read: a reply streaming into chat 2 has only chat 2 read again.
    app.state.chats[2].messages[0].content = "a trip".into();
    app.state.chats[1].append_answer(" on Kyoto");
    assert_eq!(*app.search_matches().unwrap(), [2, 3]);
    // A new search reads them all.
    app.search = "trip".into();
    assert_eq!(*app.search_matches().unwrap(), [3]);
    app.search = "kyoto".into();
    assert_eq!(*app.search_matches().unwrap(), [2]);
    // Typed on, only the chats the shorter search found are read again: chat 3 would
    // now match, behind its revision, but is not read.
    app.state.chats[2].messages[0].content = "on kyoto".into();
    app.search = "On Kyoto".into();
    assert_eq!(*app.search_matches().unwrap(), [2]);
    // A shorter search reads them all again.
    app.search = "kyoto".into();
    assert_eq!(*app.search_matches().unwrap(), [2, 3]);
}

#[test]
fn the_sidebar_search_finds_chats_by_title_or_message_and_escape_clears_it() {
    let mut app = app();
    let mut code = Chat::new(2);
    code.title = "Refactor parser".into();
    code.messages
        .push(Message::text(Role::User, "Switch the lexer to nom"));
    let mut trip = Chat::new(3);
    trip.title = "旅行计划".into();
    trip.messages
        .push(Message::text(Role::Assistant, "第二天去 Kyoto 看红叶"));
    app.state.chats.extend([code, trip]);
    let context = egui::Context::default();
    theme::apply(&context);
    let drawn = |output: &egui::FullOutput, label: &str| {
        output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == label)
        })
    };
    let output = chat_frame(&mut app, &context, vec![]);
    assert!(drawn(&output, "Refactor parser") && drawn(&output, "旅行计划"));
    chat_frame(&mut app, &context, click(&output, "搜索对话"));
    for (query, code, trip) in [
        ("kyoto", false, true),
        ("NOM", true, false),
        ("红叶", false, true),
    ] {
        app.search.clear();
        chat_frame(&mut app, &context, vec![egui::Event::Text(query.into())]);
        let output = chat_frame(&mut app, &context, vec![]);
        assert_eq!(app.search, query);
        assert_eq!(drawn(&output, "Refactor parser"), code, "{query}");
        assert_eq!(drawn(&output, "旅行计划"), trip, "{query}");
    }
    app.search = "nothing like this".into();
    let output = chat_frame(&mut app, &context, vec![]);
    assert!(drawn(&output, "没有匹配的对话"));
    // Escape in the search field clears it rather than reaching the request.
    let escape = egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    let _ = context.run(
        egui::RawInput {
            events: vec![escape],
            ..Default::default()
        },
        |context| {
            app.escape(context);
            app.sidebar(context, 1.);
        },
    );
    assert!(app.search.is_empty() && app.search_focus.is_none());
    let output = chat_frame(&mut app, &context, vec![]);
    assert!(drawn(&output, "Refactor parser") && drawn(&output, "旅行计划"));
}

#[test]
fn a_chat_is_copied_as_markdown_from_its_sidebar_menu() {
    let mut app = app();
    let mut chat = Chat::new(2);
    chat.title = "Release notes".into();
    chat.messages.push(Message::text(Role::User, "Draft them"));
    app.state.chats.push(chat);
    let context = egui::Context::default();
    theme::apply(&context);
    let output = chat_frame(&mut app, &context, vec![]);
    let mut open = click(&output, "Release notes");
    for event in &mut open {
        if let egui::Event::PointerButton { button, .. } = event {
            *button = egui::PointerButton::Secondary;
        }
    }
    chat_frame(&mut app, &context, open);
    let output = chat_frame(&mut app, &context, vec![]);
    let output = chat_frame(&mut app, &context, click(&output, "复制为 Markdown"));
    let copied = output.platform_output.commands.iter().any(|command| {
        matches!(command, egui::OutputCommand::CopyText(text)
            if text == "# Release notes\n\n## 你\n\nDraft them\n")
    });
    assert!(copied, "{:?}", output.platform_output.commands);
}

#[test]
fn crash_reports_from_an_earlier_run_are_pointed_out_until_dismissed() {
    let mut app = app();
    app.crashes = 1;
    let context = egui::Context::default();
    theme::apply(&context);
    let frame = |app: &mut JanusApp, events: Vec<egui::Event>| {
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
    let shows = |output: &egui::FullOutput| {
        output.shapes.iter().any(|shape| matches!(&shape.shape,
            egui::Shape::Text(text) if text.galley.job.text.starts_with("Janus 上次运行时出现内部错误")))
    };
    frame(&mut app, vec![]);
    let output = frame(&mut app, vec![]);
    assert!(shows(&output));
    frame(&mut app, click(&output, "关闭"));
    assert_eq!(app.crashes, 0);
    let output = frame(&mut app, vec![]);
    assert!(!shows(&output));
}

#[test]
fn a_newer_release_found_on_start_is_pointed_out_and_can_be_skipped() {
    let mut app = app();
    app.updates.notice = Some("99.0.0".into());
    let context = egui::Context::default();
    theme::apply(&context);
    let frame = |app: &mut JanusApp, events: Vec<egui::Event>| {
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
    let shows = |output: &egui::FullOutput| {
        output.shapes.iter().any(|shape| {
            matches!(&shape.shape,
            egui::Shape::Text(text) if text.galley.job.text.starts_with("Janus 99.0.0 已发布"))
        })
    };
    frame(&mut app, vec![]);
    let output = frame(&mut app, vec![]);
    assert!(shows(&output));
    frame(&mut app, click(&output, "跳过这个版本"));
    assert!(app.updates.notice.is_none() && app.dirty);
    assert_eq!(app.state.settings.preferences.skipped_update, [99, 0, 0]);
    assert_eq!(app.settings_draft.preferences.skipped_update, [99, 0, 0]);
    let output = frame(&mut app, vec![]);
    assert!(!shows(&output));
}

#[test]
fn download_on_the_notice_fetches_the_installer_for_this_computer() {
    use crate::ui::pages::settings::UpdateStatus;
    let context = egui::Context::default();
    theme::apply(&context);
    let frame = |app: &mut JanusApp, events: Vec<egui::Event>| {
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
    let installer = "https://github.com/1in0511/janus-ai/releases/download/v99.0.0/Janus-99.0.0-macos-arm64.dmg";
    for (download, opened) in [
        (Some(installer), installer),
        (None, "https://github.com/1in0511/janus-ai/releases/latest"),
    ] {
        let mut app = app();
        app.updates.notice = Some("99.0.0".into());
        app.updates.status = UpdateStatus::Available {
            version: "99.0.0".into(),
            notes: String::new(),
            download: download.map(str::to_owned),
        };
        frame(&mut app, vec![]);
        let output = frame(&mut app, vec![]);
        let output = frame(&mut app, click(&output, "下载新版本"));
        let opens: Vec<&str> = output
            .platform_output
            .commands
            .iter()
            .filter_map(|command| match command {
                egui::OutputCommand::OpenUrl(open) => Some(open.url.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(opens, [opened]);
        assert!(app.updates.notice.is_none());
    }
}

#[test]
fn the_search_shortcut_opens_the_sidebar_and_focuses_the_search() {
    let mut app = app();
    app.state.sidebar_open = false;
    let context = egui::Context::default();
    theme::apply(&context);
    let frame = |app: &mut JanusApp, events: Vec<egui::Event>| {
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
    frame(&mut app, vec![]);
    let shortcut = crate::ui::layout::sidebar::SEARCH_SHORTCUT;
    frame(
        &mut app,
        vec![egui::Event::Key {
            key: shortcut.logical_key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: shortcut.modifiers,
        }],
    );
    assert!(app.state.sidebar_open);
    let mut output = frame(&mut app, vec![]);
    for _ in 0..20 {
        output = frame(&mut app, vec![]);
    }
    assert!(app.search_focus.is_some(), "the search field has focus");
    let label = context.format_shortcut(&shortcut);
    assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
        egui::Shape::Text(text) if text.galley.job.text == label)));
    // Typing goes into the search.
    frame(&mut app, vec![egui::Event::Text("plan".into())]);
    assert_eq!(app.search, "plan");
}

#[test]
fn a_reply_that_finishes_in_the_background_asks_for_attention_once() {
    let mut app = app();
    let context = egui::Context::default();
    theme::apply(&context);
    let frame = |app: &mut JanusApp, focused: bool| {
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900., 650.),
            )),
            time: Some(context.input(|input| input.time) + 1. / 60.),
            ..Default::default()
        };
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .focused = Some(focused);
        context
            .run(input, |context| app.draw(context))
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|viewport| viewport.commands.clone())
            .unwrap_or_default()
    };
    let asked = |commands: &[egui::ViewportCommand]| {
        commands.iter().find_map(|command| match command {
            egui::ViewportCommand::RequestUserAttention(kind) => Some(*kind),
            _ => None,
        })
    };
    let finish = |app: &mut JanusApp, request: u64| {
        let (cancel, _cancelled) = tokio::sync::oneshot::channel();
        app.active.insert(1, Active::reply(request, cancel));
        (app.emit)(crate::agent::Event::Finished {
            chat: 1,
            request,
            error: None,
        });
    };
    finish(&mut app, 1);
    assert_eq!(
        asked(&frame(&mut app, false)),
        Some(egui::UserAttentionType::Informational)
    );
    assert_eq!(asked(&frame(&mut app, false)), None, "asked once");
    // In front, nothing is asked.
    finish(&mut app, 2);
    assert_eq!(asked(&frame(&mut app, true)), None);
    // Turned off, nothing is asked either.
    app.state.settings.preferences.attention = false;
    finish(&mut app, 3);
    assert_eq!(asked(&frame(&mut app, false)), None);
}

#[test]
fn a_reply_finished_out_of_view_is_marked_in_the_sidebar_until_opened() {
    let mut app = app();
    let mut other = Chat::new(2);
    other.title = "Background work".into();
    other
        .messages
        .push(Message::text(Role::User, "Run the long job"));
    app.state.chats.push(other);
    let context = egui::Context::default();
    theme::apply(&context);
    let frame = |app: &mut JanusApp| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                time: Some(context.input(|input| input.time) + 1. / 60.),
                ..Default::default()
            },
            |context| app.draw(context),
        )
    };
    let dots = |output: &egui::FullOutput, color: egui::Color32| {
        output
            .shapes
            .iter()
            .filter(
                |shape| matches!(&shape.shape, egui::Shape::Circle(circle) if circle.fill == color),
            )
            .count()
    };
    let finish = |app: &mut JanusApp, chat: u64, request: u64| {
        let (cancel, _cancelled) = tokio::sync::oneshot::channel();
        app.active.insert(chat, Active::reply(request, cancel));
        (app.emit)(crate::agent::Event::Finished {
            chat,
            request,
            error: None,
        });
    };
    let unseen = context.style().visuals.hyperlink_color;
    finish(&mut app, 1, 1);
    finish(&mut app, 2, 2);
    let output = frame(&mut app);
    assert_eq!(app.unseen.iter().copied().collect::<Vec<_>>(), [2]);
    assert_eq!(
        dots(&output, unseen),
        1,
        "only the chat out of view is marked"
    );
    app.select_chat(2);
    let output = frame(&mut app);
    assert!(app.unseen.is_empty());
    assert_eq!(dots(&output, unseen), 0);
}

#[test]
fn a_pinned_chat_with_nothing_in_it_is_not_taken_for_a_new_one() {
    let mut app = app();
    let mut chat = Chat::new(5);
    assert!(chat.is_blank());
    chat.pinned = true;
    app.state.chats.push(chat);
    let count = app.state.chats.len();
    app.new_chat();
    assert_ne!(app.state.selected, Some(5));
    assert_eq!(app.state.chats.len(), count + 1);
    let pinned = 5;
    assert!(
        crate::ui::layout::sidebar::listed(&app.state.chats, None, false)
            .iter()
            .any(|chat| chat.id == pinned)
    );
}

#[test]
fn a_pinned_chat_stays_above_newer_ones_until_unpinned() {
    let mut app = app();
    for (id, title, updated_at) in [
        (2, "Old plan", 1_000),
        (3, "Fresh idea", crate::domain::now()),
    ] {
        let mut chat = Chat::new(id);
        chat.title = title.into();
        chat.messages.push(Message::text(Role::User, title));
        chat.updated_at = updated_at;
        app.state.chats.push(chat);
    }
    let context = egui::Context::default();
    theme::apply(&context);
    let frame = |app: &mut JanusApp, events: Vec<egui::Event>| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                events,
                ..Default::default()
            },
            |context| app.draw(context),
        )
    };
    let top = |output: &egui::FullOutput, label: &str| {
        output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.job.text == label => Some(t.pos.y),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {label}"))
    };
    let right_click = |output: &egui::FullOutput, label: &str| {
        click(output, label)
            .into_iter()
            .map(|event| match event {
                egui::Event::PointerButton {
                    pos,
                    pressed,
                    modifiers,
                    ..
                } => egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers,
                },
                event => event,
            })
            .collect::<Vec<_>>()
    };
    let output = frame(&mut app, vec![]);
    assert!(top(&output, "Fresh idea") < top(&output, "Old plan"));
    frame(&mut app, right_click(&output, "Old plan"));
    let output = frame(&mut app, vec![]);
    frame(&mut app, click(&output, "置顶"));
    let pinned = |app: &JanusApp| app.state.chats.iter().find(|c| c.id == 2).unwrap().pinned;
    assert!(pinned(&app));
    assert!(app.dirty, "the pin is saved");
    frame(&mut app, vec![]);
    let output = frame(&mut app, vec![]);
    assert!(top(&output, "已置顶") < top(&output, "Old plan"));
    assert!(top(&output, "Old plan") < top(&output, "Fresh idea"));
    frame(&mut app, right_click(&output, "Old plan"));
    let output = frame(&mut app, vec![]);
    frame(&mut app, click(&output, "取消置顶"));
    assert!(!pinned(&app));
}

#[test]
fn continuing_from_a_reply_opens_a_copy_and_keeps_the_original() {
    let mut app = app();
    {
        let chat = &mut app.state.chats[0];
        chat.begin("Draft the plan".into());
        chat.title = "Plan".into();
        chat.messages[1].content = "Here is the plan.".into();
        chat.finish(None);
        chat.begin("Make it shorter".into());
        chat.messages[3].content = "Short plan.".into();
        chat.finish(None);
    }
    let context = egui::Context::default();
    theme::apply(&context);
    context.enable_accesskit();
    let frame = |app: &mut JanusApp, events: Vec<egui::Event>| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                events,
                ..Default::default()
            },
            |context| app.draw(context),
        )
    };
    let output = frame(&mut app, vec![]);
    // The first reply's button: the topmost of them.
    let branch = output
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .filter(|(_, node)| node.label() == Some("在新对话中从这里继续"))
        .filter_map(|(_, node)| node.bounds())
        .min_by(|a, b| a.y0.total_cmp(&b.y0))
        .map(|b| egui::pos2(((b.x0 + b.x1) / 2.) as f32, ((b.y0 + b.y1) / 2.) as f32))
        .expect("a branch button");
    frame(
        &mut app,
        vec![
            egui::Event::PointerMoved(branch),
            egui::Event::PointerButton {
                pos: branch,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos: branch,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    let selected = app.state.selected.unwrap();
    assert_ne!(selected, 1);
    let copy = app.state.chats.iter().find(|c| c.id == selected).unwrap();
    assert_eq!(copy.title, "Plan（分支）");
    assert_eq!(
        copy.messages
            .iter()
            .map(|m| m.content.as_str())
            .collect::<Vec<_>>(),
        ["Draft the plan", "Here is the plan."]
    );
    assert_eq!(app.state.chats[0].messages.len(), 4, "the original is kept");
    assert!(app.dirty && app.focus_input);
}

#[test]
fn keys_open_chats_in_the_sidebar_order_and_a_backslash_hides_the_list() {
    let mut app = app();
    app.state.chats[0].draft.clear();
    let now = crate::domain::now();
    for (id, title, updated_at, pinned) in [
        (2, "Newest", now, false),
        (3, "Older", now - 100, false),
        (4, "Pinned long ago", 1_000, true),
    ] {
        let mut chat = Chat::new(id);
        chat.title = title.into();
        chat.messages.push(Message::text(Role::User, title));
        chat.updated_at = updated_at;
        chat.pinned = pinned;
        app.state.chats.push(chat);
    }
    let context = egui::Context::default();
    theme::apply(&context);
    let press_with = |app: &mut JanusApp, modifiers: Modifiers, key: egui::Key| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                modifiers,
                events: vec![egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                }],
                ..Default::default()
            },
            |context| app.draw(context),
        )
    };
    let press = |app: &mut JanusApp, key: egui::Key| press_with(app, Modifiers::COMMAND, key);
    // The empty chat 1 is not listed; the pinned chat comes first.
    press(&mut app, egui::Key::Num1);
    assert_eq!(app.state.selected, Some(4));
    press(&mut app, egui::Key::Num3);
    assert_eq!(app.state.selected, Some(3));
    press(&mut app, egui::Key::Num9);
    assert_eq!(
        app.state.selected,
        Some(3),
        "no ninth chat: nothing changes"
    );
    // Command and a backslash hide the sidebar and bring it back.
    assert!(app.state.sidebar_open);
    press(&mut app, egui::Key::Backslash);
    assert!(!app.state.sidebar_open);
    press(&mut app, egui::Key::Backslash);
    assert!(app.state.sidebar_open);
    // Ctrl+Tab and Ctrl+Shift+Tab step through the same list, round from either end,
    // with nothing typed in the message box.
    let (next, previous) = (Modifiers::CTRL, Modifiers::CTRL | Modifiers::SHIFT);
    let mut visited = Vec::new();
    for modifiers in [next, next, previous, previous] {
        press_with(&mut app, modifiers, egui::Key::Tab);
        visited.push(app.state.selected.unwrap());
    }
    assert_eq!(visited, [4, 2, 4, 3]);
    assert!(app.state.chats.iter().all(|chat| chat.draft.is_empty()));
    // From a chat not in the list: the last one back, the first one on.
    app.select_chat(1);
    press_with(&mut app, previous, egui::Key::Tab);
    assert_eq!(app.state.selected, Some(3));
    app.select_chat(1);
    press_with(&mut app, next, egui::Key::Tab);
    assert_eq!(app.state.selected, Some(4));
    // Listed by folder, the keys follow the folders: the one used last first.
    let mut oldest = Chat::new(5);
    oldest.messages.push(Message::text(Role::User, "Oldest"));
    app.state.chats.push(oldest);
    for (id, folder, updated_at) in [(2, "b", now), (3, "a", now - 100), (5, "b", now - 200)] {
        let chat = app
            .state
            .chats
            .iter_mut()
            .find(|chat| chat.id == id)
            .unwrap();
        chat.set_workspace(Some(std::env::temp_dir().join(folder)));
        chat.updated_at = updated_at;
    }
    app.state.settings.preferences.chats_by_folder = true;
    let mut visited = Vec::new();
    for key in [
        egui::Key::Num1,
        egui::Key::Num2,
        egui::Key::Num3,
        egui::Key::Num4,
    ] {
        press(&mut app, key);
        visited.push(app.state.selected.unwrap());
    }
    assert_eq!(visited, [4, 2, 5, 3]);
    press_with(&mut app, next, egui::Key::Tab);
    assert_eq!(app.state.selected, Some(4));
    press_with(&mut app, previous, egui::Key::Tab);
    assert_eq!(app.state.selected, Some(3));
    // A search narrows them to what the sidebar shows; hidden with it, it narrows
    // nothing.
    app.search = "Older".into();
    press(&mut app, egui::Key::Num1);
    assert_eq!(app.state.selected, Some(3));
    press(&mut app, egui::Key::Backslash);
    assert!(!app.state.sidebar_open);
    press(&mut app, egui::Key::Num1);
    assert_eq!(app.state.selected, Some(4));
    press_with(&mut app, next, egui::Key::Tab);
    assert_eq!(app.state.selected, Some(2));
}

#[test]
fn up_arrow_in_an_empty_composer_edits_the_last_message_sent() {
    let mut app = app();
    app.state.chats[0].draft.clear();
    for (question, answer) in [("first question", "first answer"), ("second question", "")] {
        let chat = &mut app.state.chats[0];
        chat.begin(question.into());
        chat.messages.last_mut().unwrap().content = answer.into();
        chat.finish(None);
    }
    let context = egui::Context::default();
    theme::apply(&context);
    let frame = |app: &mut JanusApp, key: Option<egui::Key>| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                events: key
                    .map(|key| egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    })
                    .into_iter()
                    .collect(),
                ..Default::default()
            },
            |context| app.draw(context),
        )
    };
    app.focus_input = true;
    frame(&mut app, None);
    frame(&mut app, None);
    // The empty reply after the second question was dropped, so it is the last message.
    let last = app.state.chats[0]
        .messages
        .iter()
        .rposition(|message| message.content == "second question")
        .unwrap();
    frame(&mut app, Some(egui::Key::ArrowUp));
    let editing = app
        .editing
        .values()
        .next()
        .expect("editing the last message");
    assert_eq!(
        (editing.position, editing.content.as_str()),
        (last, "second question")
    );

    // With text in the field, the arrow moves the cursor as usual.
    app.editing.clear();
    app.state.chats[0].draft = "typing".into();
    app.focus_input = true;
    frame(&mut app, None);
    frame(&mut app, Some(egui::Key::ArrowUp));
    assert!(app.editing.is_empty());
}

#[test]
fn hovering_a_chat_in_the_sidebar_shows_the_folder_it_works_in() {
    let mut app = app();
    let root = crate::workspace::fixture();
    let mut chat = Chat::new(2);
    chat.title = "Project chat".into();
    chat.messages.push(Message::text(Role::User, "hello"));
    chat.workspace = Some(root.clone());
    app.state.chats.push(chat);
    let context = egui::Context::default();
    theme::apply(&context);
    context.style_mut(|style| style.interaction.tooltip_delay = 0.);
    let mut time = 0.;
    let mut frame = |app: &mut JanusApp, events: Vec<egui::Event>| {
        time += 0.1;
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                time: Some(time),
                events,
                ..Default::default()
            },
            |context| app.draw(context),
        )
    };
    let output = frame(&mut app, vec![]);
    let row = output
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.job.text == "Project chat" => {
                Some(t.pos + t.galley.size() / 2.)
            }
            _ => None,
        })
        .expect("the chat row");
    let mut texts = Vec::new();
    for _ in 0..5 {
        let output = frame(&mut app, vec![egui::Event::PointerMoved(row)]);
        texts = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.job.text.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        if texts.iter().any(|text| text.contains('\n')) {
            break;
        }
    }
    let path = root.display().to_string();
    assert!(
        texts
            .iter()
            .any(|text| text.starts_with("Project chat\n") && text.contains(&path)),
        "{texts:?}"
    );
}

#[test]
fn the_welcome_page_says_what_a_workspace_adds_until_one_is_chosen() {
    let mut app = app();
    let context = egui::Context::default();
    theme::apply(&context);
    let texts = |app: &mut JanusApp| {
        let output = context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                ..Default::default()
            },
            |context| app.draw(context),
        );
        output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.job.text.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let hint = |texts: &[String]| {
        texts
            .iter()
            .any(|text| text.starts_with("选择一个工作区（或把文件夹拖进窗口）后"))
    };
    let shown = texts(&mut app);
    assert!(hint(&shown), "{shown:?}");
    app.state.chats[0].set_workspace(Some(crate::workspace::fixture()));
    assert!(!hint(&texts(&mut app)));
    // Without a usable service the page asks for one instead.
    app.state.chats[0].set_workspace(None);
    app.state.settings.base_url.clear();
    let shown = texts(&mut app);
    assert!(!hint(&shown));
    assert!(
        shown
            .iter()
            .any(|text| text.starts_with("先选择一个模型服务")),
        "{shown:?}"
    );
    // A new computer can take the settings of another one.
    assert!(
        shown.iter().any(|text| text == "从另一台电脑导入设置…"),
        "{shown:?}"
    );
}

/// Draws `app` in a window of the smallest size, with `events`.
fn draw_with(
    app: &mut JanusApp,
    context: &egui::Context,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    let size = egui::Vec2::from(crate::storage::window::MIN_SIZE);
    context.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            events,
            ..Default::default()
        },
        |context| app.draw(context),
    )
}

/// The events of a click on the text `label`, which has to be shown within the window.
fn click_on(output: &egui::FullOutput, label: &str) -> Vec<egui::Event> {
    let shown = |shape: &egui::epaint::ClippedShape| match &shape.shape {
        egui::Shape::Text(text) if text.galley.job.text == label => {
            Some(text.pos + text.galley.size() / 2.)
        }
        _ => None,
    };
    let pos = output.shapes.iter().find_map(shown).expect(label);
    let [width, height] = crate::storage::window::MIN_SIZE;
    assert!(pos.x < width && pos.y < height, "{label} is at {pos:?}");
    let press = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    vec![egui::Event::PointerMoved(pos), press(true), press(false)]
}

#[test]
fn a_provider_picked_on_the_welcome_page_only_needs_its_key_pasted() {
    use crate::domain::settings::Provider;
    let mut app = app();
    app.state.settings.base_url.clear();
    app.settings_draft = app.state.settings.clone();
    let _path = attach_store(&mut app);
    let context = egui::Context::default();
    theme::apply(&context);
    for _ in 0..3 {
        draw_with(&mut app, &context, vec![]);
    }
    let output = draw_with(&mut app, &context, vec![]);
    let click = click_on(&output, "DeepSeek");
    draw_with(&mut app, &context, click);
    assert!(app.page == Page::Settings);
    let draft = &app.settings_draft;
    assert_eq!(draft.provider, Provider::DeepSeek);
    assert_eq!(draft.base_url, Provider::DeepSeek.base_url());
    assert_eq!(draft.services().count(), 1);
    // The caret stands in the field of the key.
    for _ in 0..3 {
        draw_with(&mut app, &context, vec![]);
    }
    let paste = egui::Event::Paste("sk-pasted-fixture".into());
    draw_with(&mut app, &context, vec![paste]);
    assert_eq!(app.settings_draft.api_key, "sk-pasted-fixture");
    app.close_preferences();
    assert!(!app.needs_service());
    assert_eq!(app.state.settings.provider, Provider::DeepSeek);
}

#[test]
fn a_service_without_its_key_is_not_ready_and_is_gone_on_with() {
    use crate::domain::settings::Provider;
    let mut app = app();
    app.state.settings.base_url.clear();
    app.settings_draft = app.state.settings.clone();
    let context = egui::Context::default();
    app.add_service_of(&context, Provider::Anthropic);
    app.close_preferences();
    // Its own address answers nobody without a key; a gateway may.
    assert!(app.needs_service());
    app.start("Hello".into());
    assert!(app.page == Page::Settings && app.state.chats[0].messages.is_empty());
    app.close_preferences();
    app.add_service_of(&context, Provider::Anthropic);
    assert_eq!(app.settings_draft.services().count(), 1);
    app.settings_draft.base_url = "https://gateway.example.com/v1".into();
    app.close_preferences();
    assert!(!app.needs_service());
}

#[test]
fn an_empty_chat_in_a_folder_suggests_what_to_ask_for() {
    let mut app = app();
    app.state.chats[0].draft.clear();
    let code = crate::workspace::fixture();
    std::fs::write(code.join("Cargo.toml"), "").unwrap();
    let papers = tempfile::tempdir().unwrap();
    std::fs::write(papers.path().join("report.docx"), "").unwrap();
    let context = egui::Context::default();
    theme::apply(&context);
    for (folder, label) in [
        (code.as_path(), "找一个缺陷并修好"),
        (papers.path(), "概括这些文件"),
    ] {
        app.state.chats[0].set_workspace(Some(folder.to_path_buf()));
        for _ in 0..3 {
            draw_with(&mut app, &context, vec![]);
        }
        let output = draw_with(&mut app, &context, vec![]);
        let click = click_on(&output, label);
        draw_with(&mut app, &context, click);
        // Written, not sent: it can be changed first. There is nothing more to pick.
        assert!(app.state.chats[0].draft.chars().count() > 15);
        assert!(app.state.chats[0].messages.is_empty());
        draw_with(&mut app, &context, vec![]);
        let output = draw_with(&mut app, &context, vec![]);
        assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape,
            egui::Shape::Text(text) if text.galley.job.text == label)));
        app.state.chats[0].draft.clear();
    }
    std::fs::remove_dir_all(code).unwrap();
}

#[test]
fn a_folder_other_chats_worked_in_is_opened_from_the_welcome_page() {
    let mut app = app();
    let folder = crate::workspace::fixture();
    app.state.chats.push(Chat::new(2));
    app.state.chats[1].set_workspace(Some(folder.clone()));
    let context = egui::Context::default();
    theme::apply(&context);
    for _ in 0..3 {
        draw_with(&mut app, &context, vec![]);
    }
    let output = draw_with(&mut app, &context, vec![]);
    let name = folder.file_name().unwrap().to_string_lossy().into_owned();
    let click = click_on(&output, &name);
    draw_with(&mut app, &context, click);
    assert_eq!(app.state.chats[0].workspace.as_ref(), Some(&folder));
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_first_start_offers_the_local_ollama_and_sets_it_up_in_one_click() {
    use crate::domain::settings::LocalServer;
    let mut app = app();
    app.state.settings.base_url.clear();
    app.settings_draft = app.state.settings.clone();
    let path = attach_store(&mut app);
    let context = egui::Context::default();
    theme::apply(&context);
    let frame = |app: &mut JanusApp, events: Vec<egui::Event>| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                events,
                ..Default::default()
            },
            |context| app.draw(context),
        )
    };
    let texts = |output: &egui::FullOutput| {
        output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.job.text.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    // Nothing found: the page only asks for a service.
    let output = frame(&mut app, vec![]);
    assert!(!texts(&output).iter().any(|text| text == "使用本机 Ollama"));
    // A probe that finds Ollama once a service is set up changes nothing.
    app.emit.as_ref()(crate::agent::Event::LocalServer {
        server: LocalServer::Ollama,
        models: 3,
    });
    app.events();
    assert_eq!(app.local_server, Some((LocalServer::Ollama, 3)));
    let output = frame(&mut app, vec![]);
    assert!(
        texts(&output)
            .iter()
            .any(|text| text == "这台电脑上的 Ollama 正在运行，有 3 个模型可用。"),
        "{:?}",
        texts(&output)
    );
    frame(&mut app, click(&output, "使用本机 Ollama"));
    let settings = &app.state.settings;
    assert_eq!(settings.provider, crate::domain::settings::Provider::Ollama);
    assert_eq!(settings.base_url, "http://127.0.0.1:11434/api");
    assert_eq!(settings.name, "Ollama");
    assert_eq!(settings.services().count(), 1);
    assert!(!app.needs_service());
    assert_eq!(app.local_server, None);
    // Its models are being loaded.
    assert!(app.models_loading);
    // The choice is saved like any edit in Settings.
    let saved = Store::new(path.join("state.sqlite3")).load().unwrap();
    assert_eq!(saved.settings.base_url, "http://127.0.0.1:11434/api");
    let output = frame(&mut app, vec![]);
    assert!(!texts(&output).iter().any(|text| text == "使用本机 Ollama"));
    // Ollama answering after a service was set up offers nothing.
    app.emit.as_ref()(crate::agent::Event::LocalServer {
        server: LocalServer::Ollama,
        models: 3,
    });
    app.events();
    assert_eq!(app.local_server, None);
}

#[test]
fn a_first_start_offers_a_providers_key_from_the_environment_before_a_local_model() {
    use crate::domain::settings::{LocalServer, Provider};
    let mut app = app();
    app.state.settings.base_url.clear();
    app.settings_draft = app.state.settings.clone();
    let path = attach_store(&mut app);
    let context = egui::Context::default();
    theme::apply(&context);
    let frame = |app: &mut JanusApp, events: Vec<egui::Event>| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                events,
                ..Default::default()
            },
            |context| app.draw(context),
        )
    };
    let texts = |output: &egui::FullOutput| {
        output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.job.text.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    crate::domain::settings::VARIABLES.with_borrow_mut(|variables| {
        variables.insert("DEEPSEEK_API_KEY".into(), "sk-deepseek-environment".into())
    });
    app.emit.as_ref()(crate::agent::Event::LocalServer {
        server: LocalServer::Ollama,
        models: 3,
    });
    app.emit.as_ref()(crate::agent::Event::EnvironmentKey {
        provider: Provider::DeepSeek,
        variable: "DEEPSEEK_API_KEY",
    });
    app.events();
    let output = frame(&mut app, vec![]);
    let shown = texts(&output);
    assert!(
        shown
            .iter()
            .any(|text| text == "环境变量 DEEPSEEK_API_KEY 里有 DeepSeek 的 API Key。"),
        "{shown:?}"
    );
    assert!(!shown.iter().any(|text| text == "使用本机 Ollama"));
    frame(&mut app, click(&output, "使用 DeepSeek"));
    let settings = &app.state.settings;
    assert_eq!(settings.provider, Provider::DeepSeek);
    assert_eq!(settings.base_url, Provider::DeepSeek.base_url());
    assert_eq!(settings.name, "DeepSeek");
    // The key stays in the environment, out of the settings.
    assert!(settings.api_key.is_empty());
    assert_eq!(settings.key(), "sk-deepseek-environment");
    assert_eq!(settings.services().count(), 1);
    assert!(!app.needs_service());
    assert_eq!((app.environment_key, app.local_server), (None, None));
    assert!(app.models_loading);
    let saved = Store::new(path.join("state.sqlite3")).load().unwrap();
    assert_eq!(saved.settings.base_url, Provider::DeepSeek.base_url());
    assert!(saved.settings.api_key.is_empty());
    // Found after a service was set up, it offers nothing.
    app.emit.as_ref()(crate::agent::Event::EnvironmentKey {
        provider: Provider::DeepSeek,
        variable: "DEEPSEEK_API_KEY",
    });
    app.events();
    assert_eq!(app.environment_key, None);
    crate::domain::settings::VARIABLES.with_borrow_mut(|variables| variables.clear());
}

#[test]
fn the_local_ollama_goes_beside_a_service_that_was_turned_off() {
    use crate::domain::settings::LocalServer;
    let mut app = app();
    app.state.settings.enabled = false;
    app.state.settings.chat_model = "model-of-the-service-turned-off".into();
    assert!(app.needs_service());
    app.use_local_server(LocalServer::Ollama);
    let settings = &app.state.settings;
    assert_eq!(settings.provider, crate::domain::settings::Provider::Ollama);
    assert_eq!(settings.services().count(), 2);
    assert!(
        settings
            .other_services
            .iter()
            .any(|service| service.base_url == "https://api.example.com/v1" && !service.enabled)
    );
    // Its models arrive; an embedding model listed first is passed over.
    let id = settings.id;
    assert!(settings.chat_model.is_empty());
    app.models_pending.insert(id);
    app.models_received(
        id,
        Ok(vec!["nomic-embed-text:latest".into(), "qwen3:8b".into()]),
    );
    assert_eq!(app.state.settings.selected_model(), "qwen3:8b");
    // Turned off and set up again, the same Ollama comes back on rather than a copy.
    app.state.settings.enabled = false;
    app.state
        .settings
        .switch_service(app.state.settings.other_services[0].id);
    assert!(app.needs_service());
    app.use_local_server(LocalServer::Ollama);
    let settings = &app.state.settings;
    assert_eq!(settings.services().count(), 2);
    assert_eq!((settings.id, settings.enabled), (id, true));
}

#[test]
fn a_button_takes_the_reader_back_to_the_newest_message() {
    let mut app = app();
    for i in 0..12 {
        let chat = &mut app.state.chats[0];
        chat.begin(format!("question {i}"));
        chat.messages.last_mut().unwrap().content = "A long answer line.\n\n".repeat(12);
        chat.finish(None);
    }
    let context = egui::Context::default();
    theme::apply(&context);
    context.enable_accesskit();
    let mut time = 0.;
    let mut frame = |app: &mut JanusApp, events: Vec<egui::Event>| {
        time += 1. / 60.;
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                time: Some(time),
                events,
                ..Default::default()
            },
            |context| app.draw(context),
        )
    };
    let button = |output: &egui::FullOutput| {
        output
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("回到最新消息"))
            .and_then(|(_, node)| node.bounds())
            .map(|b| egui::pos2(((b.x0 + b.x1) / 2.) as f32, ((b.y0 + b.y1) / 2.) as f32))
    };
    for _ in 0..3 {
        frame(&mut app, vec![]);
    }
    let output = frame(&mut app, vec![]);
    assert!(button(&output).is_none(), "at the newest message already");
    let middle = egui::pos2(600., 300.);
    frame(
        &mut app,
        vec![
            egui::Event::PointerMoved(middle),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0., 4000.),
                modifiers: Modifiers::NONE,
            },
        ],
    );
    // Let the smooth scroll run out.
    let mut output = frame(&mut app, vec![]);
    for _ in 0..120 {
        output = frame(&mut app, vec![]);
    }
    let pos = button(&output).expect("a way back down");
    let click = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(
        &mut app,
        vec![egui::Event::PointerMoved(pos), click(true), click(false)],
    );
    frame(&mut app, vec![]);
    let output = frame(&mut app, vec![]);
    assert!(button(&output).is_none(), "back at the newest message");
}

#[test]
fn chat_instructions_are_set_from_the_composer_and_can_be_cleared() {
    let mut app = app();
    let context = egui::Context::default();
    theme::apply(&context);
    context.enable_accesskit();
    let frame = |app: &mut JanusApp, events: Vec<egui::Event>| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                events,
                ..Default::default()
            },
            |context| app.draw(context),
        )
    };
    let labelled = |output: &egui::FullOutput, label: &str| {
        let bounds = output
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some(label))
            .and_then(|(_, node)| node.bounds())
            .unwrap_or_else(|| panic!("missing {label}"));
        let pos = egui::pos2(
            ((bounds.x0 + bounds.x1) / 2.) as f32,
            ((bounds.y0 + bounds.y1) / 2.) as f32,
        );
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ]
    };
    let output = frame(&mut app, vec![]);
    frame(
        &mut app,
        labelled(&output, "对话指令：为这个对话设定角色或要求"),
    );
    assert_eq!(app.chat_instructions, Some((1, String::new())));
    // The field takes the keyboard, not the message box behind it.
    frame(&mut app, vec![]);
    let output = frame(&mut app, vec![egui::Event::Text("Play a pirate.".into())]);
    assert_eq!(app.state.chats[0].draft, "保留的对话草稿");
    frame(&mut app, click(&output, "保存"));
    assert_eq!(app.chat_instructions, None);
    assert_eq!(app.state.chats[0].instructions, "Play a pirate.");
    assert!(app.dirty);
    // Escape leaves them as they were.
    let output = frame(&mut app, vec![]);
    frame(&mut app, click(&output, "指令"));
    frame(&mut app, vec![]);
    frame(&mut app, vec![egui::Event::Text(" Arr.".into())]);
    frame(
        &mut app,
        vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    );
    assert_eq!(app.chat_instructions, None);
    assert_eq!(app.state.chats[0].instructions, "Play a pirate.");
    // Clearing and saving removes them.
    let output = frame(&mut app, vec![]);
    let output = frame(&mut app, click(&output, "指令"));
    let output = frame(&mut app, click(&output, "清除"));
    frame(&mut app, click(&output, "保存"));
    assert_eq!(app.state.chats[0].instructions, "");
}

#[test]
fn instructions_another_chat_has_can_be_picked_to_start_from() {
    let mut app = app();
    let context = egui::Context::default();
    theme::apply(&context);
    let frame = |app: &mut JanusApp, events: Vec<egui::Event>| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                events,
                ..Default::default()
            },
            |context| app.draw(context),
        )
    };
    let translator = "You are a translator.\nTranslate everything into French.";
    for (id, instructions, at) in [
        (2, translator, 20),
        (3, "Be brief.", 10),
        (4, translator, 5),
    ] {
        let mut chat = Chat::new(id);
        chat.begin("Hello".into());
        chat.instructions = instructions.into();
        chat.updated_at = at;
        app.state.chats.push(chat);
    }
    app.chat_instructions = Some((1, String::new()));
    frame(&mut app, vec![]);
    let output = frame(&mut app, vec![]);
    frame(&mut app, click(&output, "用其他对话的指令"));
    let output = frame(&mut app, vec![]);
    // Each is listed once, by its first line.
    let listed = |label: &str| {
        output
            .shapes
            .iter()
            .filter(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == label)
            })
            .count()
    };
    assert_eq!(listed("You are a translator."), 1);
    assert_eq!(listed("Be brief."), 1);
    frame(&mut app, click(&output, "You are a translator."));
    assert_eq!(app.chat_instructions, Some((1, translator.to_owned())));
    let output = frame(&mut app, vec![]);
    frame(&mut app, click(&output, "保存"));
    assert_eq!(app.state.chats[0].instructions, translator);
}

#[test]
fn long_chat_instructions_keep_save_on_screen_and_the_dialog_closes_with_its_chat() {
    let mut app = app();
    let context = egui::Context::default();
    theme::apply(&context);
    context.enable_accesskit();
    let frame = |app: &mut JanusApp, events: Vec<egui::Event>| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                events,
                ..Default::default()
            },
            |context| app.draw(context),
        )
    };
    app.chat_instructions = Some((1, "你是一位船长。".repeat(400)));
    frame(&mut app, vec![]);
    let output = frame(&mut app, vec![]);
    let save = output
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("保存"))
        .and_then(|(_, node)| node.bounds())
        .unwrap();
    assert!(save.y1 < 650., "Save is off screen at {}", save.y1);
    frame(&mut app, click(&output, "保存"));
    assert!(
        app.state.chats[0]
            .instructions
            .starts_with("你是一位船长。")
    );
    // Moving to another chat closes the dialog without writing to either chat.
    app.chat_instructions = Some((1, "Only for chat one".into()));
    frame(&mut app, vec![]);
    app.new_chat();
    frame(&mut app, vec![]);
    assert_eq!(app.chat_instructions, None);
    assert!(
        app.state
            .chats
            .iter()
            .all(|chat| chat.instructions != "Only for chat one")
    );
}

#[test]
fn a_chat_with_only_instructions_stays_listed_and_is_not_reused() {
    // Nor one holding only an attachment.
    for attachment in [false, true] {
        let mut app = app();
        app.new_chat();
        let id = app.state.selected.unwrap();
        assert_ne!(id, 1);
        let chat = app.state.chats.iter_mut().find(|c| c.id == id).unwrap();
        if attachment {
            chat.draft_attachments.push(Default::default());
        } else {
            chat.instructions = "Play a pirate.".into();
        }
        assert!(
            crate::ui::layout::sidebar::listed(&app.state.chats, None, false)
                .iter()
                .any(|chat| chat.id == id)
        );
        app.state.selected = Some(1);
        app.new_chat();
        assert_ne!(app.state.selected, Some(id));
        assert_ne!(app.state.selected, Some(1));
    }
}

#[test]
fn a_reply_can_be_edited_in_place_without_asking_the_model_again() {
    let mut app = app();
    let chat = &mut app.state.chats[0];
    chat.begin("Tell me a story".into());
    chat.append_answer("Once upon a time.");
    chat.finish(None);
    chat.begin("Go on".into());
    chat.append_answer("The end.");
    chat.finish(None);
    let context = egui::Context::default();
    theme::apply(&context);
    context.enable_accesskit();
    let frame = |app: &mut JanusApp, events: Vec<egui::Event>| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                events,
                ..Default::default()
            },
            |context| app.draw(context),
        )
    };
    let edit_buttons = |output: &egui::FullOutput| {
        let mut buttons: Vec<_> = output
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .filter(|(_, node)| node.label() == Some("编辑回复"))
            .filter_map(|(_, node)| node.bounds())
            .map(|b| egui::pos2(((b.x0 + b.x1) / 2.) as f32, ((b.y0 + b.y1) / 2.) as f32))
            .collect();
        buttons.sort_by(|a, b| a.y.total_cmp(&b.y));
        buttons
    };
    let press = |pos: egui::Pos2| {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ]
    };
    frame(&mut app, vec![]);
    let output = frame(&mut app, vec![]);
    let buttons = edit_buttons(&output);
    assert_eq!(buttons.len(), 2, "one per reply");
    // The earlier reply, not only the last one.
    frame(&mut app, press(buttons[0]));
    let edit = app.editing.values().next().expect("editing the reply");
    assert_eq!(
        (edit.position, edit.content.as_str()),
        (1, "Once upon a time.")
    );
    frame(&mut app, vec![]);
    let output = frame(
        &mut app,
        vec![egui::Event::Text(" There was a dragon.".into())],
    );
    frame(&mut app, click(&output, "保存"));
    let chat = &app.state.chats[0];
    assert_eq!(chat.messages.len(), 4, "nothing was cut or added");
    assert_eq!(
        chat.messages[1].content,
        "Once upon a time. There was a dragon."
    );
    assert_eq!(chat.messages[3].content, "The end.");
    assert!(app.editing.is_empty());
    assert!(app.active.is_empty(), "no request was sent");
    assert!(app.background_requests.is_empty());
    assert!(app.dirty);
}

#[test]
fn the_arrows_beside_a_regenerated_reply_go_back_to_an_earlier_one() {
    let mut app = app();
    let chat = &mut app.state.chats[0];
    chat.begin("讲个故事".into());
    chat.append_answer("第一个故事");
    chat.restart_from(0, "讲个故事").unwrap();
    chat.append_answer("第二个故事");
    let context = egui::Context::default();
    context.enable_accesskit();
    theme::apply(&context);
    egui_extras::install_image_loaders(&context);
    let button = |output: &egui::FullOutput, label: &str| {
        output
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .find_map(|(_, node)| {
                (node.label().is_some_and(|l| l == label))
                    .then(|| node.bounds())
                    .flatten()
            })
            .map(|bounds| {
                egui::pos2(
                    ((bounds.x0 + bounds.x1) / 2.) as f32,
                    ((bounds.y0 + bounds.y1) / 2.) as f32,
                )
            })
    };
    let shows = |output: &egui::FullOutput, text: &str| {
        output
            .shapes
            .iter()
            .any(|shape| matches!(&shape.shape, egui::Shape::Text(t) if t.galley.job.text == text))
    };
    chat_frame(&mut app, &context, vec![]);
    let output = chat_frame(&mut app, &context, vec![]);
    assert!(shows(&output, "2 / 2"));
    let pos = button(&output, "上一个版本").expect("the previous-version button");
    let press = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    chat_frame(
        &mut app,
        &context,
        vec![egui::Event::PointerMoved(pos), press(true), press(false)],
    );
    assert_eq!(app.state.chats[0].messages[1].content, "第一个故事");
    assert!(app.dirty);
    let output = chat_frame(&mut app, &context, vec![]);
    assert!(shows(&output, "1 / 2"));
}

#[test]
fn a_long_history_draws_only_the_chats_in_view() {
    let mut app = app();
    let now = crate::domain::now();
    for index in 0..3000u64 {
        let mut chat = Chat::new(100 + index);
        chat.title = format!("History {index}");
        chat.messages.push(Message::text(Role::User, "hello"));
        // One a day, going back about eight years.
        chat.updated_at = now - index * 86_400;
        app.state.chats.push(chat);
    }
    let context = egui::Context::default();
    theme::apply(&context);
    let output = context.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900., 650.),
            )),
            ..Default::default()
        },
        |context| app.draw(context),
    );
    let texts: Vec<String> = output
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some(t.galley.job.text.clone()),
            _ => None,
        })
        .collect();
    let rows = texts
        .iter()
        .filter(|text| text.starts_with("History "))
        .count();
    assert!((5..40).contains(&rows), "{rows} rows drawn");
    for label in ["今天", "最近一周", "最近 30 天"] {
        assert!(texts.iter().any(|text| text == label), "{label}: {texts:?}");
    }
}

#[test]
fn a_folder_dropped_on_a_chat_becomes_its_workspace() {
    let mut app = app();
    let root = crate::workspace::fixture();
    let note = root.join("note.txt");
    std::fs::write(&note, "hi").unwrap();
    let context = egui::Context::default();
    let drop = |app: &mut JanusApp, paths: &[&std::path::Path]| {
        let dropped_files = paths
            .iter()
            .map(|path| egui::DroppedFile {
                path: Some(path.to_path_buf()),
                ..Default::default()
            })
            .collect();
        let _ = context.run(
            egui::RawInput {
                dropped_files,
                ..Default::default()
            },
            |context| app.dropped_attachments(context),
        );
    };
    let opened = crate::workspace::Workspace::open(&root).unwrap().root;
    drop(&mut app, &[&root]);
    assert_eq!(app.state.chats[0].workspace.as_ref(), Some(&opened));

    // With a file beside it, the folder is not attached and nothing else changes.
    app.state.chats[0].set_workspace(None);
    app.toast = None;
    drop(&mut app, &[&root, &note]);
    assert!(app.state.chats[0].workspace.is_none());
    let toast = app.toast.as_ref().expect("a hint about the folder");
    assert!(toast.message.contains("文件夹"), "{}", toast.message);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_local_openai_compatible_server_is_set_up_as_such_a_service() {
    use crate::domain::settings::{ApiProtocol, LocalServer, Provider};
    for (server, address) in [
        (LocalServer::LmStudio, "http://localhost:1234/v1"),
        (LocalServer::LlamaCpp, "http://localhost:8080/v1"),
        (LocalServer::Vllm, "http://localhost:8000/v1"),
        (LocalServer::SgLang, "http://localhost:30000/v1"),
    ] {
        let mut app = app();
        app.state.settings.base_url.clear();
        app.settings_draft = app.state.settings.clone();
        app.emit.as_ref()(crate::agent::Event::LocalServer { server, models: 2 });
        app.events();
        assert_eq!(app.local_server, Some((server, 2)));
        app.use_local_server(server);
        let settings = &app.state.settings;
        assert_eq!(settings.provider, Provider::OpenAi);
        assert_eq!(settings.base_url, address);
        assert_eq!(settings.name, server.label());
        assert_eq!(settings.protocol, ApiProtocol::ChatCompletions);
        assert!(settings.api_key.is_empty());
        assert!(!app.needs_service());
        assert_eq!(app.local_server, None);
    }
}

#[test]
fn the_workspace_button_offers_the_folders_other_chats_used() {
    let first = crate::workspace::fixture();
    let second = crate::workspace::fixture();
    let mut app = app();
    app.state.chats[0].draft.clear();
    let mut older = Chat::new(2);
    older.set_workspace(Some(first.clone()));
    older.updated_at = 10;
    let mut newer = Chat::new(3);
    newer.set_workspace(Some(second.clone()));
    newer.updated_at = 20;
    let mut same = Chat::new(4);
    same.set_workspace(Some(first.clone()));
    same.updated_at = 5;
    app.state.chats.extend([older, newer, same]);
    assert_eq!(app.recent_workspaces(0), [second.clone(), first.clone()]);
    // A chat's own folder is not offered again.
    assert_eq!(app.recent_workspaces(1), std::slice::from_ref(&second));

    crate::platform::editors::pretend_installed();
    let context = egui::Context::default();
    theme::apply(&context);
    chat_frame(&mut app, &context, vec![]);
    let output = chat_frame(&mut app, &context, vec![]);
    chat_frame(&mut app, &context, click(&output, "选择工作区"));
    // The menu opens instead of the folder dialog.
    let name = second.file_name().unwrap().to_string_lossy().into_owned();
    let output = chat_frame(&mut app, &context, vec![]);
    assert!(app.state.chats[0].workspace.is_none());
    chat_frame(&mut app, &context, click(&output, &name));
    assert_eq!(
        app.state.chats[0].workspace.as_deref(),
        Some(Workspace::open(&second).unwrap().root.as_path())
    );
    // With a folder chosen, the menu also offers to show it in the file manager.
    let reveal = crate::ui::components::workspace_picker::reveal_label();
    let output = chat_frame(&mut app, &context, vec![]);
    let shown = |output: &egui::FullOutput| {
        output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == reveal)
        })
    };
    assert!(!shown(&output));
    chat_frame(&mut app, &context, click(&output, &name));
    let output = chat_frame(&mut app, &context, vec![]);
    assert!(shown(&output));
    // And to open it in a code editor installed here.
    chat_frame(&mut app, &context, click(&output, "在 Zed 中打开"));
    let folder = janus::paths::plain(&Workspace::open(&second).unwrap().root);
    assert_eq!(
        crate::platform::editors::OPENED.with(|opened| opened.take()),
        [("Zed", vec![folder.clone()])]
    );
    // The button's right-click menu offers the editors too, after its own items.
    let output = chat_frame(&mut app, &context, vec![]);
    let mut events = click(&output, &name);
    for event in &mut events {
        if let egui::Event::PointerButton { button, .. } = event {
            *button = egui::PointerButton::Secondary;
        }
    }
    chat_frame(&mut app, &context, events);
    let output = chat_frame(&mut app, &context, vec![]);
    assert!(shown(&output), "{reveal} is in the menu");
    chat_frame(&mut app, &context, click(&output, "在 VS Code 中打开"));
    assert_eq!(
        crate::platform::editors::OPENED.with(|opened| opened.take()),
        [("VS Code", vec![folder])]
    );
    // A folder that is gone is not handed to an editor, which would make a file there.
    std::fs::remove_dir_all(&second).unwrap();
    app.edit_folder(0, 0);
    assert!(
        crate::platform::editors::OPENED
            .with(|opened| opened.take())
            .is_empty()
    );
    assert!(app.toast.take().is_some());
    std::fs::remove_dir_all(first).unwrap();
}

#[test]
fn a_folder_that_is_gone_is_not_handed_to_the_file_manager() {
    let gone = crate::workspace::fixture();
    std::fs::remove_dir_all(&gone).unwrap();
    assert_eq!(
        super::super::settings_data::show_folder(&gone),
        Err("文件夹不存在")
    );
}

#[test]
fn models_named_by_hand_are_offered_with_the_listed_ones_and_when_listing_fails() {
    let mut app = app();
    let id = app.state.settings.id;
    app.state.settings.connection.custom_models =
        "my-deployment, gpt-fixture,\n my-deployment".into();
    app.state.settings.connection.clear_models();
    app.state.settings.chat_model.clear();
    app.models_pending.insert(id);
    app.models_received(id, Ok(vec!["gpt-fixture".into()]));
    assert_eq!(
        app.state.settings.connection.known_models,
        ["gpt-fixture", "my-deployment"]
    );
    // A service that lists no models, such as one without /models: the named ones are
    // offered, and the first is picked.
    app.state.settings.connection.clear_models();
    app.state.settings.chat_model.clear();
    app.models_pending.insert(id);
    app.models_received(id, Err("HTTP 404".into()));
    assert_eq!(
        app.state.settings.connection.known_models,
        ["my-deployment", "gpt-fixture"]
    );
    assert_eq!(app.state.settings.selected_model(), "my-deployment");
    assert!(app.models_error.is_some());
}

#[test]
fn a_chat_model_never_picked_by_hand_stays_put_as_settings_shows_other_services() {
    let mut app = app();
    app.state.settings.chat_model.clear();
    app.settings_draft = app.state.settings.clone();
    let first = app.state.settings.id;
    app.models_pending.insert(first);
    app.models_received(first, Ok(vec!["model-a".into(), "model-b".into()]));
    // The service's model was not listed, so its first one is taken, and named.
    assert_eq!(app.state.settings.chat_model, "model-a");
    let chosen = app.state.settings.chat_model.clone();
    // Settings adds a service and shows it: chats keep the model they had.
    app.settings_draft.add_service();
    app.settings_edited();
    app.save_settings();
    assert_eq!(app.state.settings.chat_model, chosen);
    assert_eq!(app.state.settings.selected_model(), chosen);
    // Shown again, the first service changes nothing either.
    app.settings_draft.switch_service(first);
    app.settings_edited();
    app.save_settings();
    assert_eq!(app.state.settings.selected_model(), chosen);
}

#[test]
fn a_saved_address_keeps_its_slash_in_the_field_while_it_is_typed() {
    let mut app = app();
    app.settings_draft = app.state.settings.clone();
    app.settings_draft.connection.base_url = "https://api.example.com/".into();
    app.settings_edited();
    app.save_settings();
    assert_eq!(app.state.settings.base_url, "https://api.example.com");
    assert_eq!(app.settings_draft.base_url, "https://api.example.com/");
    // Typing on from there gives what was meant.
    app.settings_draft.connection.base_url.push_str("v1");
    app.settings_edited();
    app.save_settings();
    assert_eq!(app.state.settings.base_url, "https://api.example.com/v1");
}

#[test]
fn a_sidebar_menu_stays_with_its_chat_while_the_list_scrolls() {
    let mut app = app();
    let now = crate::domain::now();
    for id in 2..62 {
        let mut chat = Chat::new(id);
        chat.title = format!("Chat {id}");
        chat.messages.push(Message::text(Role::User, "hello"));
        chat.updated_at = now - id * 60;
        app.state.chats.push(chat);
    }
    let context = egui::Context::default();
    theme::apply(&context);
    let frame = |app: &mut JanusApp, events: Vec<egui::Event>| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                events,
                ..Default::default()
            },
            |context| app.draw(context),
        )
    };
    let scroll = |app: &mut JanusApp, by: f32| {
        frame(
            app,
            vec![
                egui::Event::PointerMoved(egui::pos2(60., 620.)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0., -by),
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        for _ in 0..30 {
            frame(app, vec![]);
        }
    };
    frame(&mut app, vec![]);
    scroll(&mut app, 400.);
    let output = frame(&mut app, vec![]);
    // A row well inside the list, after some have scrolled out of view above it.
    let (target, pos) = output
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.job.text.starts_with("Chat ") => {
                Some((t.galley.job.text.clone(), t.pos + t.galley.size() / 2.))
            }
            _ => None,
        })
        .filter(|(_, pos)| (380.0..480.0).contains(&pos.y))
        .min_by(|a, b| a.1.y.total_cmp(&b.1.y))
        .expect("a row in view");
    frame(
        &mut app,
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Secondary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Secondary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    let output = frame(&mut app, vec![]);
    assert!(
        output.shapes.iter().any(|s| matches!(&s.shape,
            egui::Shape::Text(t) if t.galley.job.text == "置顶")),
        "the menu is open"
    );
    // The list moves on under the open menu, as with a trackpad's momentum.
    scroll(&mut app, 130.);
    let output = frame(&mut app, vec![]);
    frame(&mut app, click(&output, "置顶"));
    let pinned: Vec<_> = app
        .state
        .chats
        .iter()
        .filter(|chat| chat.pinned)
        .map(|chat| chat.title.clone())
        .collect();
    assert_eq!(pinned, [target]);
}

#[test]
fn a_folder_s_mcp_servers_stop_once_no_chat_there_uses_them() {
    let mut app = app();
    let root = crate::workspace::fixture();
    let mut second = crate::domain::Chat::new(2);
    second.set_workspace(Some(root.clone()));
    app.state.chats[0].set_workspace(Some(root.clone()));
    app.state.chats.push(second);
    for id in [1, 2] {
        let tools = SessionTools::new(Workspace::open(&root).unwrap());
        tools.set_mcp(&[crate::agent::mcp::tests::fake("folder-servers")]);
        crate::agent::run_request(tools.prepare()).unwrap();
        app.tool_sessions.insert(id, tools);
    }
    assert!(crate::agent::mcp::serves(&root));
    // Another chat there still uses them.
    app.delete_chat(1);
    assert!(crate::agent::mcp::serves(&root));
    app.delete_chat(2);
    assert!(!crate::agent::mcp::serves(&root));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_chat_opened_again_goes_on_with_its_own_model() {
    let mut app = app();
    app.state.settings.connection.known_models = vec!["model-a".into(), "model-b".into()];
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

    app.select_chat(2);
    assert_eq!(app.state.settings.selected_model(), "model-b");
    app.select_chat(1);
    assert_eq!(app.state.settings.selected_model(), "model-a");
    // Picked in a chat and not yet sent with, it is still that chat's when it is opened
    // again.
    app.choose_model("model-b".into());
    app.select_chat(2);
    app.choose_model("model-a".into());
    app.select_chat(1);
    assert_eq!(app.state.settings.selected_model(), "model-b");
    app.select_chat(2);
    assert_eq!(app.state.settings.selected_model(), "model-a");
    // A model no longer offered leaves the one in use.
    app.state.settings.connection.known_models = vec!["model-c".into()];
    app.chat_models.clear();
    app.choose_model("model-c".into());
    app.chat_models.clear();
    app.select_chat(1);
    assert_eq!(app.state.settings.selected_model(), "model-c");
    assert_eq!(app.settings_draft.chat_model, "model-c");
}

#[test]
fn models_used_lately_come_first_in_a_long_list() {
    let mut app = app();
    let answered = |chat: &mut Chat, model: &str, at: u64| {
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
        chat.updated_at = at;
    };
    app.state.settings.connection.known_models = ["a", "b", "c"]
        .iter()
        .map(|name| format!("model-{name}"))
        .collect();
    answered(&mut app.state.chats[0], "model-c", 20);
    // A short list stays in its order.
    let short = app.offered_models();
    assert_eq!(
        short.first().map(String::as_str),
        Some("model-a"),
        "{short:?}"
    );
    app.state.settings.connection.known_models =
        ('a'..='l').map(|name| format!("model-{name}")).collect();
    let mut older = Chat::new(2);
    answered(&mut older, "model-k", 10);
    app.state.chats.push(older);
    let mut gone = Chat::new(3);
    answered(&mut gone, "model-z", 30);
    app.state.chats.push(gone);
    let offered = app.offered_models();
    assert_eq!(
        &offered[..3],
        ["model-c", "model-k", "model-a"],
        "{offered:?}"
    );
    assert_eq!(offered.len(), app.state.settings.model_names().len());
    assert!(
        !offered.contains(&"model-z".to_owned()),
        "no longer offered"
    );
}

#[test]
fn a_new_chat_can_start_in_the_folder_another_chat_works_in() {
    let mut app = app();
    let root = crate::workspace::fixture();
    let opened = crate::workspace::Workspace::open(&root).unwrap().root;
    let mut project = Chat::new(2);
    project.title = "Project chat".into();
    project.messages.push(Message::text(Role::User, "hello"));
    project.set_workspace(Some(opened.clone()));
    app.state.chats.push(project);
    app.next_chat = 3;
    // Not "新对话", which the new chat below is called too.
    app.state.chats[0].title = "Plain chat".into();
    let context = egui::Context::default();
    theme::apply(&context);
    let frame = |app: &mut JanusApp, events: Vec<egui::Event>| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                events,
                ..Default::default()
            },
            |context| app.draw(context),
        )
    };
    let right_click = |output: &egui::FullOutput, label: &str| {
        let mut events = click(output, label);
        for event in &mut events {
            if let egui::Event::PointerButton { button, .. } = event {
                *button = egui::PointerButton::Secondary;
            }
        }
        events
    };
    // From the sidebar menu of a chat with a folder.
    let output = frame(&mut app, vec![]);
    frame(&mut app, right_click(&output, "Project chat"));
    let output = frame(&mut app, vec![]);
    frame(&mut app, click(&output, "在此文件夹新建对话"));
    let selected = app.state.selected.unwrap();
    assert_ne!(selected, 2);
    let chat = app
        .state
        .chats
        .iter()
        .find(|chat| chat.id == selected)
        .unwrap();
    assert!(chat.messages.is_empty());
    assert_eq!(chat.workspace.as_ref(), Some(&opened));
    // With the keyboard, from that chat: the same empty chat, not another one.
    let chats = app.state.chats.len();
    app.select_chat(2);
    frame(
        &mut app,
        vec![egui::Event::Key {
            key: egui::Key::N,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND | Modifiers::SHIFT,
        }],
    );
    assert_eq!(app.state.selected, Some(selected));
    assert_eq!(app.state.chats.len(), chats);
    // A chat with no folder has no such item, and the keys make a plain new chat.
    let output = frame(&mut app, vec![]);
    frame(&mut app, right_click(&output, "Plain chat"));
    let output = frame(&mut app, vec![]);
    let shown = |label: &str| {
        output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == label)
        })
    };
    assert!(shown("删除对话"), "the menu is open");
    assert!(!shown("在此文件夹新建对话"));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn chats_can_be_listed_under_the_folder_each_works_in() {
    let mut app = app();
    let root = crate::workspace::fixture();
    let opened = crate::workspace::Workspace::open(&root).unwrap().root;
    for folder in ["site", "a/app", "b/app"] {
        std::fs::create_dir_all(opened.join(folder)).unwrap();
    }
    for (id, title, folder, updated, pinned) in [
        (2, "Site old", Some("site"), 100, false),
        (3, "App A", Some("a/app"), 300, false),
        (4, "Plain", None, 200, false),
        (5, "Site new", Some("site"), 400, false),
        (6, "Pinned", Some("a/app"), 50, true),
        (7, "App B", Some("b/app"), 150, false),
    ] {
        let mut chat = Chat::new(id);
        chat.title = title.into();
        chat.messages.push(Message::text(Role::User, "hello"));
        chat.set_workspace(folder.map(|folder| opened.join(folder)));
        chat.updated_at = updated;
        chat.pinned = pinned;
        app.state.chats.push(chat);
    }
    app.next_chat = 10;
    app.state.chats[0].draft.clear();
    let ids = |app: &JanusApp, by_folder| {
        crate::ui::layout::sidebar::listed(&app.state.chats, None, by_folder)
            .iter()
            .map(|chat| chat.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&app, false), [6, 5, 3, 4, 7, 2]);
    assert_eq!(ids(&app, true), [6, 5, 2, 3, 4, 7]);

    let context = egui::Context::default();
    theme::apply(&context);
    let frame = |app: &mut JanusApp, events: Vec<egui::Event>| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                events,
                ..Default::default()
            },
            |context| app.draw(context),
        )
    };
    let right_click = |output: &egui::FullOutput, label: &str| {
        let mut events = click(output, label);
        for event in &mut events {
            if let egui::Event::PointerButton { button, .. } = event {
                *button = egui::PointerButton::Secondary;
            }
        }
        events
    };
    let top = |output: &egui::FullOutput, label: &str| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == label => Some(text.pos.y),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{label} is not drawn"))
    };
    let drawn = |output: &egui::FullOutput, label: &str| {
        output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == label)
        })
    };
    app.state.settings.preferences.chats_by_folder = true;
    let output = frame(&mut app, vec![]);
    let order = [
        "已置顶",
        "Pinned",
        "site",
        "Site new",
        "Site old",
        "a/app",
        "App A",
        "没有文件夹",
        "Plain",
        "b/app",
        "App B",
    ];
    for pair in order.windows(2) {
        assert!(top(&output, pair[0]) < top(&output, pair[1]), "{pair:?}");
    }
    // A folder's heading starts a chat there, the one whose menu is open even when the
    // list changes under it.
    frame(&mut app, right_click(&output, "site"));
    let plain = app
        .state
        .chats
        .iter_mut()
        .find(|chat| chat.id == 4)
        .unwrap();
    plain.updated_at = 500;
    let output = frame(&mut app, vec![]);
    assert!(top(&output, "没有文件夹") < top(&output, "site"));
    assert!(drawn(&output, "按时间分组"));
    frame(&mut app, click(&output, "在此文件夹新建对话"));
    let selected = app.state.selected.unwrap();
    let chat = app
        .state
        .chats
        .iter()
        .find(|chat| chat.id == selected)
        .unwrap();
    assert!(chat.messages.is_empty());
    assert_eq!(chat.workspace.as_ref(), Some(&opened.join("site")));
    // Any heading lists them by date again, and back.
    app.dirty = false;
    let output = frame(&mut app, vec![]);
    frame(&mut app, right_click(&output, "没有文件夹"));
    let output = frame(&mut app, vec![]);
    assert!(!drawn(&output, "在此文件夹新建对话"));
    frame(&mut app, click(&output, "按时间分组"));
    assert!(!app.state.settings.preferences.chats_by_folder);
    assert!(app.dirty);
    let output = frame(&mut app, vec![]);
    assert!(!drawn(&output, "a/app") && drawn(&output, "1970 年"));
    frame(&mut app, right_click(&output, "1970 年"));
    let output = frame(&mut app, vec![]);
    frame(&mut app, click(&output, "按文件夹分组"));
    assert!(app.state.settings.preferences.chats_by_folder);
    assert!(app.settings_draft.preferences.chats_by_folder);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn folder_headings_out_of_view_keep_their_place_in_the_list() {
    let mut app = app();
    let root = crate::workspace::fixture();
    for id in 0..40 {
        let mut chat = Chat::new(id + 2);
        chat.title = format!("Chat {id:02}");
        chat.messages.push(Message::text(Role::User, "hello"));
        chat.set_workspace(Some(root.join(format!("f{id:02}"))));
        chat.updated_at = 1000 - id;
        app.state.chats.push(chat);
    }
    app.next_chat = 50;
    app.state.chats[0].draft.clear();
    app.state.settings.preferences.chats_by_folder = true;
    let context = egui::Context::default();
    theme::apply(&context);
    let frame = |app: &mut JanusApp, events: Vec<egui::Event>| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                events,
                ..Default::default()
            },
            |context| app.draw(context),
        )
    };
    let scroll = |app: &mut JanusApp, by: f32| {
        frame(
            app,
            vec![
                egui::Event::PointerMoved(egui::pos2(60., 620.)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0., -by),
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        for _ in 0..30 {
            frame(app, vec![]);
        }
    };
    let rows = |output: &egui::FullOutput| -> Vec<(String, f32)> {
        output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.job.text.starts_with("Chat ") => {
                    Some((t.galley.job.text.clone(), t.pos.y))
                }
                _ => None,
            })
            .collect()
    };
    frame(&mut app, vec![]);
    scroll(&mut app, 300.);
    let before = rows(&frame(&mut app, vec![]));
    assert!(
        !before.iter().any(|(title, _)| title == "Chat 00"),
        "{before:?}"
    );
    // Rows move just as far as the list does, while headings above go out of view.
    scroll(&mut app, 200.);
    let after = rows(&frame(&mut app, vec![]));
    let moved: Vec<_> = before
        .iter()
        .filter_map(|(title, y)| {
            let now = after.iter().find(|(other, _)| other == title)?.1;
            Some(y - now)
        })
        .collect();
    assert!(moved.len() > 2, "{before:?} {after:?}");
    assert!(moved.iter().all(|by| (by - 200.).abs() < 0.5), "{moved:?}");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn chats_picked_with_cmd_or_shift_are_deleted_together_and_come_back_together() {
    let mut app = app();
    for (id, title, updated) in [
        (2, "Alpha", 400),
        (3, "Beta", 300),
        (4, "Gamma", 200),
        (5, "Delta", 100),
    ] {
        let mut chat = Chat::new(id);
        chat.title = title.into();
        chat.messages.push(Message::text(Role::User, "hello"));
        chat.updated_at = updated;
        app.state.chats.push(chat);
    }
    app.next_chat = 6;
    app.select_chat(2);
    let order: Vec<u64> = app.state.chats.iter().map(|chat| chat.id).collect();
    let context = egui::Context::default();
    theme::apply(&context);
    let frame = |app: &mut JanusApp, modifiers: Modifiers, events: Vec<egui::Event>| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                modifiers,
                events,
                ..Default::default()
            },
            |context| app.draw(context),
        )
    };
    let pick = |app: &mut JanusApp, modifiers: Modifiers, title: &str| {
        let output = frame(app, Modifiers::NONE, vec![]);
        frame(app, modifiers, click(&output, title));
    };
    // Cmd adds the open chat with the first one picked, and takes a picked one out.
    pick(&mut app, Modifiers::COMMAND, "Beta");
    assert_eq!(app.marked, [2, 3]);
    pick(&mut app, Modifiers::COMMAND, "Gamma");
    pick(&mut app, Modifiers::COMMAND, "Alpha");
    assert_eq!(app.marked, [3, 4]);
    assert_eq!(app.state.selected, Some(2), "picking opens nothing");
    // A plain click opens a chat and lets the picked ones go; Shift picks a run.
    pick(&mut app, Modifiers::NONE, "Beta");
    assert!(app.marked.is_empty());
    assert_eq!(app.state.selected, Some(3));
    pick(&mut app, Modifiers::SHIFT, "Delta");
    assert_eq!(app.marked, [3, 4, 5]);
    pick(&mut app, Modifiers::SHIFT, "Gamma");
    assert_eq!(app.marked, [3, 4], "a run from the chat picked first");
    // Their menu deletes them all, once confirmed.
    let output = frame(&mut app, Modifiers::NONE, vec![]);
    let mut events = click(&output, "Gamma");
    for event in &mut events {
        if let egui::Event::PointerButton { button, .. } = event {
            *button = egui::PointerButton::Secondary;
        }
    }
    frame(&mut app, Modifiers::NONE, events);
    let output = frame(&mut app, Modifiers::NONE, vec![]);
    frame(&mut app, Modifiers::NONE, click(&output, "删除 2 个对话"));
    assert!(app.state.chats.iter().any(|chat| chat.id == 4), "not yet");
    // The dialog names them.
    frame(&mut app, Modifiers::NONE, vec![]);
    let output = frame(&mut app, Modifiers::NONE, vec![]);
    assert!(
        output.shapes.iter().any(|shape| matches!(&shape.shape,
            egui::Shape::Text(text) if text.galley.job.text.ends_with("：\n“Beta”\n“Gamma”"))),
        "the chats are named"
    );
    app.confirm_pending();
    let left: Vec<u64> = app.state.chats.iter().map(|chat| chat.id).collect();
    assert!(!left.contains(&3) && !left.contains(&4), "{left:?}");
    assert!(left.contains(&2) && left.contains(&5));
    assert!(app.marked.is_empty());
    assert_ne!(app.state.selected, Some(3), "the open chat went with them");
    // Undo puts both back where they were.
    app.undo_delete();
    let back: Vec<u64> = app
        .state
        .chats
        .iter()
        .map(|chat| chat.id)
        .filter(|id| order.contains(id))
        .collect();
    assert_eq!(back, order);
    assert_eq!(app.state.selected, Some(3));
}

#[test]
fn escape_lets_chats_picked_in_the_sidebar_go_after_what_is_in_front() {
    let mut app = app();
    app.marked = vec![1, 2];
    app.find = Some(crate::ui::pages::conversation::Find::new(1));
    let context = egui::Context::default();
    let escape = |app: &mut JanusApp| {
        let _ = context.run(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }],
                ..Default::default()
            },
            |context| app.escape(context),
        );
    };
    escape(&mut app);
    assert!(app.find.is_none());
    assert_eq!(app.marked, [1, 2]);
    escape(&mut app);
    assert!(app.marked.is_empty());
    // Hidden with the sidebar, or another chat opened, they go too.
    app.marked = vec![1, 2];
    app.state.sidebar_open = false;
    let _ = context.run(egui::RawInput::default(), |context| app.draw(context));
    assert!(app.marked.is_empty());
    app.state.sidebar_open = true;
    app.marked = vec![1, 2];
    app.new_chat();
    assert!(app.marked.is_empty());
}

#[test]
fn a_changed_file_is_shown_or_its_path_copied_only_inside_the_chats_folder() {
    use crate::ui::components::execution_log::FileAsk;
    let mut app = app();
    let root = crate::workspace::fixture();
    let project = root.join("project");
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(project.join("src/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(root.join("outside.txt"), "secret\n").unwrap();
    let opened = crate::workspace::Workspace::open(&project).unwrap().root;
    app.state.chats[0].set_workspace(Some(opened.clone()));
    let context = egui::Context::default();
    let ask = |app: &mut JanusApp, asked: FileAsk| {
        let output = context.run(egui::RawInput::default(), |context| {
            app.file_asked(context, asked.clone())
        });
        let shown = crate::app::settings_data::SHOWN.with(|shown| shown.take());
        let copied = output
            .platform_output
            .commands
            .iter()
            .find_map(|command| match command {
                egui::OutputCommand::CopyText(text) => Some(text.clone()),
                _ => None,
            });
        let toast = app.toast.take().map(|toast| toast.message);
        (shown, copied, toast)
    };
    let (shown, _, toast) = ask(&mut app, FileAsk::Reveal("src/main.rs".into()));
    assert_eq!(shown, [opened.join("src/main.rs")]);
    assert_eq!(toast, None);
    let (_, copied, _) = ask(&mut app, FileAsk::CopyPath("./src/main.rs".into()));
    let copied = copied.expect("the path is copied");
    assert!(
        std::path::Path::new(&copied).ends_with("src/main.rs"),
        "{copied}"
    );
    assert!(std::path::Path::new(&copied).is_absolute(), "{copied}");
    // In an editor: one that takes folders opens the file in the folder's window.
    crate::platform::editors::pretend_installed();
    let opened_in = || crate::platform::editors::OPENED.with(|opened| opened.take());
    let plain = |path: &std::path::Path| janus::paths::plain(path);
    let (_, _, toast) = ask(&mut app, FileAsk::Edit("src/main.rs".into(), 0));
    assert_eq!(toast, None);
    assert_eq!(
        opened_in(),
        [(
            "VS Code",
            vec![plain(&opened), plain(&opened.join("src/main.rs"))]
        )]
    );
    ask(&mut app, FileAsk::Edit("src/main.rs".into(), 1));
    assert_eq!(
        opened_in(),
        [("Zed", vec![plain(&opened.join("src/main.rs"))])]
    );
    // Out of the folder, or gone: nothing opens, and the user is told.
    let outside = root.join("outside.txt").display().to_string();
    for path in ["../outside.txt", &outside, "src/gone.rs"] {
        let (shown, copied, toast) = ask(&mut app, FileAsk::Reveal(path.into()));
        assert!(shown.is_empty() && copied.is_none(), "{path}");
        assert!(toast.is_some(), "{path}");
        let (_, _, toast) = ask(&mut app, FileAsk::Edit(path.into(), 0));
        assert!(opened_in().is_empty(), "{path}");
        assert!(toast.is_some(), "{path}");
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_file_a_reply_names_opens_in_an_editor_at_its_line_or_else_in_the_file_manager() {
    let mut app = app();
    let root = crate::workspace::fixture();
    let project = root.join("project");
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(project.join("src/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(root.join("outside.txt"), "secret\n").unwrap();
    let opened = crate::workspace::Workspace::open(&project).unwrap().root;
    app.state.chats[0].set_workspace(Some(opened.clone()));
    let file = opened.join("src/main.rs");
    // No editor here: the file is shown in the file manager.
    app.file_named("src/main.rs:3");
    assert_eq!(
        crate::app::settings_data::SHOWN.with(|shown| shown.take()),
        std::slice::from_ref(&file)
    );
    assert!(app.toast.take().is_none());
    // The first editor found opens it at the line and column.
    crate::platform::editors::pretend_installed();
    app.file_named("src/main.rs:3:5");
    let mut at = janus::paths::plain(&file).into_os_string();
    at.push(":3:5");
    assert_eq!(
        crate::platform::editors::OPENED.with(|opened| opened.take()),
        [(
            "VS Code",
            vec![
                janus::paths::plain(&opened),
                std::path::PathBuf::from("--goto"),
                std::path::PathBuf::from(at)
            ]
        )]
    );
    // From a reply in the chat, with a click.
    app.state.chats[0].draft.clear();
    app.state.chats[0]
        .messages
        .push(Message::text(Role::User, "Where is it?"));
    app.state.chats[0]
        .messages
        .push(Message::text(Role::Assistant, "In `src/main.rs:1`."));
    let context = egui::Context::default();
    theme::apply(&context);
    let link = |output: &egui::FullOutput| {
        output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => {
                let job = &text.galley.job;
                let index = job.sections.iter().position(|section| {
                    &job.text[section.byte_range.clone()] == "src/main.rs:1"
                        && section.format.underline.width > 0.
                })?;
                let glyph = text.galley.rows.iter().find_map(|row| {
                    row.glyphs
                        .iter()
                        .find(|glyph| glyph.section_index as usize == index)
                })?;
                Some(text.pos + glyph.logical_rect().center().to_vec2())
            }
            _ => None,
        })
    };
    // The name becomes a link once another thread has found the file.
    let mut point = None;
    for _ in 0..500 {
        point = link(&chat_frame(&mut app, &context, vec![]));
        if point.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let point = point.expect("the file name is a link");
    let press = |pressed| egui::Event::PointerButton {
        pos: point,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    chat_frame(&mut app, &context, vec![egui::Event::PointerMoved(point)]);
    chat_frame(&mut app, &context, vec![press(true), press(false)]);
    // `chat_frame` draws the page alone; the app takes the click where a whole frame
    // does, after the page.
    let _ = context.run(egui::RawInput::default(), |context| app.toast(context, 1.));
    let opened_files = crate::platform::editors::OPENED.with(|opened| opened.take());
    assert_eq!(opened_files.len(), 1);
    assert!(
        opened_files[0].1[2]
            .to_string_lossy()
            .ends_with("main.rs:1"),
        "{opened_files:?}"
    );
    // Outside the folder, also by a link in it, or gone: nothing opens, and the user is
    // told.
    #[cfg(unix)]
    std::os::unix::fs::symlink(&root, opened.join("up")).unwrap();
    for named in ["../outside.txt", "src/gone.rs:1", "up/outside.txt"] {
        app.file_named(named);
        assert!(app.toast.take().is_some(), "{named}");
        assert!(
            crate::platform::editors::OPENED
                .with(|opened| opened.take())
                .is_empty(),
            "{named}"
        );
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn picked_chats_have_a_bar_to_delete_or_let_them_go() {
    let mut app = app();
    for (id, title, updated) in [(2, "Alpha", 300), (3, "Beta", 200), (4, "Gamma", 100)] {
        let mut chat = Chat::new(id);
        chat.title = title.into();
        chat.messages.push(Message::text(Role::User, "hello"));
        chat.updated_at = updated;
        app.state.chats.push(chat);
    }
    app.next_chat = 5;
    app.select_chat(2);
    let context = egui::Context::default();
    theme::apply(&context);
    let frame = |app: &mut JanusApp, modifiers: Modifiers, events: Vec<egui::Event>| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                modifiers,
                events,
                ..Default::default()
            },
            |context| app.draw(context),
        )
    };
    let text = |output: &egui::FullOutput, wanted: &str| {
        output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == wanted => {
                Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
            }
            _ => None,
        })
    };
    let output = frame(&mut app, Modifiers::NONE, vec![]);
    assert!(text(&output, "已选 2 个").is_none());
    frame(&mut app, Modifiers::COMMAND, click(&output, "Gamma"));
    let output = frame(&mut app, Modifiers::NONE, vec![]);
    assert!(text(&output, "已选 2 个").is_some(), "the bar shows");
    frame(&mut app, Modifiers::NONE, click(&output, "删除"));
    assert!(
        matches!(&app.confirm, Some(crate::app::confirm::Pending::DeleteChats(ids)) if ids == &[2, 4])
    );
    app.dismiss_confirm();
    let output = frame(&mut app, Modifiers::NONE, vec![]);
    frame(&mut app, Modifiers::NONE, click(&output, "取消"));
    assert!(app.marked.is_empty());
    let output = frame(&mut app, Modifiers::NONE, vec![]);
    assert!(text(&output, "已选 2 个").is_none(), "the bar goes");
    // In English too, it fits the sidebar.
    crate::i18n::english_on_this_thread(true);
    app.marked = vec![2, 3];
    frame(&mut app, Modifiers::NONE, vec![]);
    let output = frame(&mut app, Modifiers::NONE, vec![]);
    let cancel = text(&output, "Cancel").expect("the bar in English");
    let selected = text(&output, "2 selected").unwrap();
    let delete = text(&output, "Delete").unwrap();
    crate::i18n::english_on_this_thread(false);
    assert!(selected.right() < delete.left() && delete.right() < cancel.left());
    assert!(
        cancel.right() <= crate::ui::theme::SIDEBAR_WIDTH,
        "{cancel:?}"
    );
}
