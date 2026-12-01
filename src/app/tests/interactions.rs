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
