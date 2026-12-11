use super::*;
use crate::{
    agent::Reporter,
    inference::{ToolCall, Turn, TurnProgress},
};

fn has_reply_caret(output: &egui::FullOutput) -> bool {
    output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Rect(rect) if rect.rect.size() == egui::vec2(2., 12.)))
}

#[test]
fn reply_caret_follows_text_events_instead_of_the_whole_agent_run() {
    for fail in [false, true] {
        let mut app = app();
        let context = egui::Context::default();
        theme::apply(&context);
        egui_extras::install_image_loaders(&context);
        app.state.chats[0].draft.clear();
        app.state.chats[0].begin("Synthetic task".into());
        app.state.chats[0].start_trace(7);
        let (cancel, _cancelled) = oneshot::channel();
        app.active.insert(1, Active::reply(7, cancel));
        let emit = app.emit.clone();
        let mut reporter = Reporter::new(move |step| {
            emit(Event::Step {
                chat: 1,
                request: 7,
                step,
            });
        });
        let text = |app: &mut JanusApp, content: &str| {
            (app.emit)(Event::Delta {
                chat: 1,
                request: 7,
                text: content.into(),
            });
            app.events();
        };
        reporter.model_started(1);
        reporter.progress(TurnProgress::Receiving);
        text(&mut app, "I'll inspect the workspace.");
        assert!(has_reply_caret(&chat_frame(&mut app, &context, vec![])));

        let call = ToolCall {
            id: "inspect-1".into(),
            name: "list_directory".into(),
            arguments: r#"{"path":"."}"#.into(),
            ..Default::default()
        };
        reporter.progress(TurnProgress::ToolPreparing(call.clone()));
        app.events();
        assert!(!has_reply_caret(&chat_frame(&mut app, &context, vec![])));
        reporter.model_finished(Ok(&Turn {
            calls: vec![call.clone()],
            ..Default::default()
        }));
        reporter.tool_started(&call);
        app.events();
        assert!(!has_reply_caret(&chat_frame(&mut app, &context, vec![])));

        reporter.tool_finished(&call, r#"{"entries":[]}"#, None);
        text(&mut app, "\n\n");
        reporter.model_started(2);
        reporter.progress(TurnProgress::Reasoning(
            crate::domain::execution::TextUpdate {
                offset: 0,
                text: "Inspecting the result.".into(),
            },
        ));
        app.events();
        assert!(app.active.contains_key(&1));
        assert!(!has_reply_caret(&chat_frame(&mut app, &context, vec![])));

        reporter.progress(TurnProgress::ReasoningFinished);
        reporter.progress(TurnProgress::Receiving);
        app.events();
        assert!(!has_reply_caret(&chat_frame(&mut app, &context, vec![])));
        text(&mut app, "The workspace is empty.");
        assert!(has_reply_caret(&chat_frame(&mut app, &context, vec![])));
        if fail {
            (app.emit)(Event::Finished {
                chat: 1,
                request: 7,
                error: Some("Synthetic model failure".into()),
            });
            app.events();
        } else {
            app.stop(1);
        }
        assert!(!has_reply_caret(&chat_frame(&mut app, &context, vec![])));
    }
}

#[test]
fn a_retracted_attempt_leaves_the_reply_and_ignores_other_requests() {
    let mut app = app();
    app.state.chats[0].begin("Synthetic task".into());
    app.state.chats[0].start_trace(7);
    let (cancel, _cancelled) = oneshot::channel();
    app.active.insert(1, Active::reply(7, cancel));
    for (request, event) in [
        (7, Some("plan\n\n")),
        (7, Some("half a")),
        (7, None),
        (6, None),
        (7, Some("done")),
    ] {
        (app.emit)(match event {
            Some(text) => Event::Delta {
                chat: 1,
                request,
                text: text.into(),
            },
            None => Event::Retract {
                chat: 1,
                request,
                bytes: "half a".len(),
            },
        });
    }
    app.events();
    // The retraction of a request no longer running is ignored.
    assert_eq!(
        app.state.chats[0].messages.last().unwrap().content,
        "plan\n\ndone"
    );
}
