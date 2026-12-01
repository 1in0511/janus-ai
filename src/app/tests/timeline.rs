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
