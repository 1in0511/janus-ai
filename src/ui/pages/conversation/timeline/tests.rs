use super::*;
use crate::{
    domain::{
        Chat,
        execution::{Step, StepKind, StepStatus},
    },
    ui::theme,
};

fn tool(id: &str, title: &str, args: serde_json::Value) -> Step {
    let mut step = Step::new(id.into(), StepKind::Tool, title.into());
    step.arguments = args.to_string();
    step.finish(StepStatus::Completed, "完成");
    step
}

fn append(chat: &mut Chat, text: &str) {
    chat.messages.last_mut().unwrap().content.push_str(text);
}

fn fixture() -> Chat {
    let mut chat = Chat::new(1);
    chat.begin("Synthetic task".into());
    chat.start_trace(9);
    let mut model = Step::new("model:1".into(), StepKind::Model, "模型决策".into());
    chat.update_step(9, model.clone());
    append(
        &mut chat,
        "先读取文件。\n\n```rust\nlet first = 1;\n```\n\n",
    );
    model.finish(StepStatus::Completed, "模型决定调用 1 个工具");
    chat.update_step(9, model);
    chat.update_step(
        9,
        tool(
            "read",
            "读取文件 · first.rs",
            serde_json::json!({"path":"first.rs"}),
        ),
    );
    append(&mut chat, "\n\n");
    let mut next = Step::new("model:2".into(), StepKind::Model, "模型决策".into());
    chat.update_step(9, next.clone());
    append(&mut chat, "读取完成，接下来执行检查。");
    next.thinking = "根据读取结果继续检查。".into();
    next.finish(StepStatus::Completed, "第二轮决策完成");
    next.thinking_finished_at = Some(next.started_at + 500);
    chat.update_step(9, next);
    chat.update_step(
        9,
        tool(
            "run",
            "执行命令 · cargo check",
            serde_json::json!({"command":"cargo check"}),
        ),
    );
    append(&mut chat, "\n\n检查完成。");
    chat
}

fn position(output: &egui::FullOutput, text: &str) -> egui::Pos2 {
    output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(shape) if shape.galley.job.text.trim_end() == text => Some(shape.pos),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing {text}"))
}

fn frame(
    context: &egui::Context,
    chat: &Chat,
    streaming: bool,
    events: Vec<egui::Event>,
) -> (egui::FullOutput, egui::Rect) {
    let mut rect = egui::Rect::NOTHING;
    let output = context.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900., 3000.),
            )),
            time: Some(context.input(|input| input.time) + 1. / 60.),
            events,
            ..Default::default()
        },
        |context| {
            egui::CentralPanel::default().show(context, |ui| {
                rect = ui
                    .scope(|ui| {
                        show(
                            ui,
                            Reply {
                                message: &chat.messages[1],
                                traces: &chat.traces.iter().collect::<Vec<_>>(),
                                streaming,
                                latest: true,
                                cull: false,
                                busy: streaming,
                                undoable: false,
                                models: &[],
                                settings: &Default::default(),
                                versions: None,
                            },
                            &mut None,
                        )
                    })
                    .response
                    .rect;
            });
        },
    );
    (output, rect)
}

#[test]
fn streamed_actions_stay_between_their_prose_and_survive_reloading() {
    let context = egui::Context::default();
    theme::apply(&context);
    egui_extras::install_image_loaders(&context);
    let mut chat = fixture();
    for streaming in [true, false] {
        for _ in 0..40 {
            frame(&context, &chat, streaming, vec![]);
        }
        let output = frame(&context, &chat, streaming, vec![]).0;
        let order = [
            "先读取文件。",
            "let first = 1;",
            "first.rs",
            "思考完成",
            "读取完成，接下来执行检查。",
            "cargo check",
            "检查完成。",
        ];
        for pair in order.windows(2) {
            assert!(
                position(&output, pair[0]).y < position(&output, pair[1]).y,
                "{} before {}",
                pair[0],
                pair[1]
            );
        }
        chat = serde_json::from_str(&serde_json::to_string(&chat).unwrap()).unwrap();
    }
}

#[test]
fn copy_is_below_the_last_action_and_copies_all_prose_once() {
    let context = egui::Context::default();
    theme::apply(&context);
    let mut chat = fixture();
    // A failed or cancelled run can end after a tool, without final prose.
    let end = chat.traces[0].steps.last().unwrap().text_offset.unwrap();
    chat.messages[1].content.truncate(end);
    for _ in 0..40 {
        frame(&context, &chat, false, vec![]);
    }
    let (output, rect) = frame(&context, &chat, false, vec![]);
    let pos = egui::pos2(rect.left() + 12., rect.bottom() - 12.);
    assert!(pos.y > position(&output, "cargo check").y + 20.);
    let (output, _) = frame(
        &context,
        &chat,
        false,
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    let (_, text) = crate::platform::copied::take_rich().expect("the reply is copied");
    assert_eq!(text, chat.messages[1].content);
    assert!(
        !output
            .platform_output
            .commands
            .iter()
            .any(|command| matches!(command, egui::OutputCommand::CopyText(_)))
    );
}

#[test]
fn a_finished_reply_names_the_model_that_wrote_it() {
    let context = egui::Context::default();
    theme::apply(&context);
    let mut chat = fixture();
    let shows = |output: &egui::FullOutput, text: &str| {
        output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(shape) if shape.galley.job.text == text)
        })
    };
    // Chats from before models were recorded show nothing.
    let output = frame(&context, &chat, false, vec![]).0;
    assert!(!shows(&output, "first-model"));
    let models = chat.traces[0]
        .steps
        .iter_mut()
        .filter(|step| step.kind == StepKind::Model);
    for (step, name) in models.zip(["first-model", "last-model"]) {
        step.model = Some(name.into());
    }
    for _ in 0..40 {
        frame(&context, &chat, true, vec![]);
    }
    assert!(!shows(
        &frame(&context, &chat, true, vec![]).0,
        "last-model"
    ));
    for _ in 0..40 {
        frame(&context, &chat, false, vec![]);
    }
    let output = frame(&context, &chat, false, vec![]).0;
    assert!(shows(&output, "last-model"));
    assert!(!shows(&output, "first-model"));
    assert!(position(&output, "last-model").y > position(&output, "检查完成。").y);
}

#[test]
fn pending_and_invalid_positions_keep_all_text_and_actions_without_splitting_utf8() {
    let mut chat = fixture();
    for step in &mut chat.traces[0].steps {
        step.text_offset = None;
    }
    let traces = [&chat.traces[0]];
    let result = parts(&chat.messages[1].content, &traces);
    // All but the first call to the model, which has nothing to say.
    let end = chat.traces[0].steps.len();
    assert!(matches!(&result[0], Part::Actions { steps, .. } if *steps == (1..end)));
    assert!(
        matches!(&result[1], Part::Text(range) if *range == (0..chat.messages[1].content.len()))
    );
    chat.traces[0].steps[1].text_offset = Some(1);
    chat.traces[0].steps[2].text_offset = Some(usize::MAX);
    let traces = [&chat.traces[0]];
    let result = parts(&chat.messages[1].content, &traces);
    assert!(
        result
            .iter()
            .filter(|part| matches!(part, Part::Actions { .. }))
            .count()
            > 1
    );
    let text: String = parts(&chat.messages[1].content, &traces)
        .iter()
        .filter_map(|part| match part {
            Part::Text(range) => Some(&chat.messages[1].content[range.clone()]),
            _ => None,
        })
        .collect();
    assert_eq!(text, chat.messages[1].content);
}

#[test]
fn a_call_to_the_model_has_a_line_only_while_it_is_waited_for_or_when_it_failed() {
    let model = |status, detail: &str| {
        let mut step = Step::new("model:1".into(), StepKind::Model, "模型决策".into());
        step.detail = detail.into();
        if status != StepStatus::Running {
            step.finish(status, detail);
        }
        step
    };
    let shown = |text: &str, steps: Vec<Step>| {
        let trace = Trace {
            message: 1,
            request: 1,
            steps,
        };
        let parts = parts(text, &[&trace]);
        parts
            .iter()
            .filter(|part| matches!(part, Part::Actions { .. }))
            .count()
    };
    let waiting = model(StepStatus::Running, "等待模型服务响应");
    let read = tool(
        "read",
        "读取文件 · a.rs",
        serde_json::json!({"path":"a.rs"}),
    );
    assert_eq!(shown("", vec![waiting.clone()]), 1);
    // Once it says or does something, that is what the reader sees.
    assert_eq!(shown("I will read", vec![waiting.clone()]), 0);
    assert_eq!(shown("", vec![waiting.clone(), read.clone()]), 1);
    assert_eq!(
        shown("", vec![model(StepStatus::Completed, "模型已完成回复")]),
        0
    );
    assert_eq!(shown("", vec![model(StepStatus::Stopped, "执行已停止")]), 0);
    assert_eq!(shown("", vec![model(StepStatus::Failed, "连接中断")]), 1);
    // Text goes on over a call that has no line: a reply cut off and continued reads as one.
    let mut again = model(StepStatus::Completed, "模型已完成回复");
    again.text_offset = Some(4);
    let trace = Trace {
        message: 1,
        request: 2,
        steps: vec![again],
    };
    assert!(matches!(&parts("one two", &[&trace])[..], [Part::Text(range)] if *range == (0..7)));
}

#[test]
fn a_reply_adds_up_its_calls_and_prices_them_only_when_every_model_has_a_price() {
    use crate::domain::{
        execution::Usage,
        model::{ContextSource, ModelContext, Price},
    };
    let mut chat = Chat::new(1);
    chat.begin("Plan it".into());
    chat.start_trace(1);
    for (id, model, input) in [
        ("model:1", "priced", 1_000_000),
        ("model:2", "priced", 500_000),
    ] {
        let mut step = Step::new(id.into(), StepKind::Model, "Model".into());
        step.model = Some(model.into());
        step.usage = Some(Usage {
            input,
            cached: 0,
            output: 1_000,
        });
        step.finish(StepStatus::Completed, "done");
        chat.update_step(1, step);
    }
    let traces: Vec<_> = chat.traces.iter().collect();
    let mut settings = crate::domain::Settings::default();
    let mut context = ModelContext::new(200_000, None, ContextSource::ModelsDev).unwrap();
    context.price = Some(Price {
        input: 2.,
        output: 10.,
        cache_read: None,
    });
    settings
        .connection
        .model_contexts
        .insert("priced".into(), context);
    let total = spend(&traces, &settings).unwrap();
    assert_eq!(total.usage.input, 1_500_000);
    assert_eq!(total.usage.output, 2_000);
    assert!((total.cost.unwrap() - (3. + 0.02)).abs() < 1e-9);
    // A call by a model without a known price leaves the cost out, not low.
    let mut step = Step::new("model:3".into(), StepKind::Model, "Model".into());
    step.model = Some("unpriced".into());
    step.usage = Some(Usage::default());
    step.finish(StepStatus::Completed, "done");
    chat.update_step(1, step);
    let traces: Vec<_> = chat.traces.iter().collect();
    assert_eq!(spend_of(&traces, &settings), None);
    // Without reported usage there is nothing to show.
    assert!(spend(&[], &settings).is_none());
}

fn spend_of(traces: &[&Trace], settings: &crate::domain::Settings) -> Option<f64> {
    spend(traces, settings).and_then(|spend| spend.cost)
}

#[test]
fn a_reply_is_dated_from_its_first_step_and_timed_by_its_requests() {
    let step = |id: &str, started: u64, finished: Option<u64>| {
        let mut step = Step::new(id.into(), StepKind::Model, "模型决策".into());
        step.started_at = started;
        step.finished_at = finished;
        step
    };
    let trace = |steps| Trace {
        message: 1,
        request: 1,
        steps,
    };
    // A first request of 12 s with a tool step, continued an hour later for 3 s, and its
    // changes undone the next day.
    let first = trace(vec![
        step("model:1", 1_000_000, Some(1_008_000)),
        step("tool:1", 1_008_000, Some(1_012_000)),
    ]);
    let later = trace(vec![
        step("model:2", 4_600_000, Some(4_603_000)),
        step("undo:1", 90_000_000, Some(90_000_500)),
    ]);
    assert_eq!(
        written(&[&first, &later]),
        Some(message::Written {
            at: 1_000_000,
            took: 15_000,
        })
    );
    // Older chats kept no times; a step still running counts until where it began.
    assert_eq!(written(&[&trace(vec![step("model:1", 0, None)])]), None);
    assert_eq!(written(&[]), None);
    assert_eq!(
        written(&[&trace(vec![step("model:1", 5_000, None)])]),
        Some(message::Written { at: 5_000, took: 0 })
    );
}
