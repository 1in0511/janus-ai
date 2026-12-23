use super::*;
use crate::domain::execution::{Step, StepKind, Trace};

mod tool_chips;

#[test]
fn configured_thinking_and_tool_expansion_apply_without_removing_manual_controls() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    let mut preferences = crate::domain::settings::Preferences {
        thinking: crate::domain::settings::Expansion::Expanded,
        tool_details_expanded: true,
        ..Default::default()
    };
    crate::ui::theme::apply_preferences(&context, preferences);
    let mut thinking = Step::new("model:1".into(), StepKind::Model, "Thinking".into());
    thinking.thinking = "Persistent reasoning".into();
    thinking.finish(StepStatus::Completed, "done");
    let mut tool = Step::new("tool:1".into(), StepKind::Tool, "读取文件".into());
    tool.output = "Visible tool output".into();
    tool.finish(StepStatus::Completed, "done");
    let trace = Trace {
        message: 1,
        request: 1,
        steps: vec![thinking, tool],
    };
    let output = advance(&context, &trace, 32);
    assert!(contains(&output, "Persistent reasoning"));
    assert!(contains(&output, "Visible tool output"));
    preferences.thinking = crate::domain::settings::Expansion::Collapsed;
    crate::ui::theme::apply_preferences(&context, preferences);
    let output = advance(&context, &trace, 32);
    assert!(!contains(&output, "Persistent reasoning"));
    assert!(contains(&output, "Visible tool output"));
}

fn frame(context: &egui::Context, trace: &Trace, events: Vec<egui::Event>) -> egui::FullOutput {
    frame_in(context, trace, true, events)
}

fn frame_in(
    context: &egui::Context,
    trace: &Trace,
    latest: bool,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    context.run(
        egui::RawInput {
            time: Some(context.input(|input| input.time) + 1. / 60.),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900., 650.),
            )),
            events,
            ..Default::default()
        },
        |context| {
            egui::CentralPanel::default().show(context, |ui| {
                let place = Place { latest, last: true };
                show(ui, trace.request, &trace.steps, place, &mut None);
            });
        },
    )
}

fn contains(output: &egui::FullOutput, text: &str) -> bool {
    output.shapes.iter().any(|shape| {
        matches!(&shape.shape, egui::Shape::Text(text_shape)
            if text_shape.galley.job.text.contains(text)
            && shape.clip_rect.intersects(egui::Rect::from_min_size(text_shape.pos, text_shape.galley.size())))
    })
}

fn advance(context: &egui::Context, trace: &Trace, frames: usize) -> egui::FullOutput {
    let mut output = frame(context, trace, vec![]);
    for _ in 1..frames {
        output = frame(context, trace, vec![]);
    }
    output
}

fn click_tag(output: &egui::FullOutput, title: &str) -> Vec<egui::Event> {
    let position = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(shape) if shape.galley.job.text == title => {
                Some(shape.pos + shape.galley.size() / 2.)
            }
            _ => None,
        })
        .unwrap();
    vec![
        egui::Event::PointerMoved(position),
        egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        },
        egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        },
    ]
}

#[test]
fn thinking_collapses_before_reply_finishes_and_can_be_reopened_and_collapsed() {
    let context = egui::Context::default();
    let mut step = Step::new("model:1".into(), StepKind::Model, "Model thinking".into());
    step.thinking = "先检查 **边界条件**。\n\n```rust\nlet answer = 42;\n```".into();
    let mut trace = Trace {
        message: 1,
        request: 1,
        steps: vec![step],
    };
    let live = advance(&context, &trace, 32);
    assert!(contains(&live, "正在思考"));
    assert!(contains(&live, "边界条件"));
    assert!(contains(&live, "let answer = 42;"));

    trace.steps[0].thinking_finished_at = Some(trace.steps[0].started_at + 4000);
    let collapsed = advance(&context, &trace, 30);
    assert_eq!(trace.steps[0].status, StepStatus::Running);
    assert!(contains(&collapsed, "思考了 4 秒"));
    assert!(!contains(&collapsed, "边界条件"));
    frame(&context, &trace, click_tag(&collapsed, "思考了 4 秒"));
    let expanded = advance(&context, &trace, 32);
    assert!(contains(&expanded, "边界条件"));
    assert!(contains(&expanded, "let answer = 42;"));
    trace.steps[0].finish(StepStatus::Completed, "模型已完成回复");
    let expanded = advance(&context, &trace, 32);
    assert!(contains(&expanded, "边界条件"));
    frame(&context, &trace, click_tag(&expanded, "思考了 4 秒"));
    let collapsed = advance(&context, &trace, 32);
    assert!(!contains(&collapsed, "边界条件"));
}

#[test]
fn old_saved_reasoning_is_visible_and_plain_models_have_no_thinking_section() {
    let context = egui::Context::default();
    let mut step = Step::new("model:1".into(), StepKind::Model, "Model".into());
    step.reasoning_content = Some("Previously saved reasoning.".into());
    let mut saved = serde_json::to_value(step).unwrap();
    saved.as_object_mut().unwrap().remove("thinking");
    let mut trace = Trace {
        message: 1,
        request: 1,
        steps: vec![serde_json::from_value(saved).unwrap()],
    };
    advance(&context, &trace, 32);
    assert!(contains(
        &frame(&context, &trace, vec![]),
        "Previously saved reasoning."
    ));
    trace.steps[0].reasoning_content = None;
    assert!(!contains(&frame(&context, &trace, vec![]), "正在思考"));
}

#[test]
fn manual_collapse_survives_stream_updates_and_compact_typography_is_local() {
    let context = egui::Context::default();
    let mut step = Step::new("model:1".into(), StepKind::Model, "Model".into());
    step.thinking = "Streaming reasoning. ".repeat(12);
    let mut trace = Trace {
        message: 1,
        request: 1,
        steps: vec![step],
    };
    let first = advance(&context, &trace, 32);
    let body = first
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text.starts_with("Streaming reasoning.") => {
                Some(text)
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(
        body.galley.job.sections[0].format.font_id.size,
        crate::ui::theme::TRACE_BODY_FONT_SIZE
    );
    assert!(body.galley.size().x > 600.);
    assert!(body.pos.x + body.galley.size().x <= 900.);
    frame(&context, &trace, click_tag(&first, "正在思考"));
    trace.steps[0].thinking.push_str(" More received text.");
    let closed = advance(&context, &trace, 32);
    assert!(!contains(&closed, "Streaming reasoning."));
    assert!(!contains(&closed, "More received text."));
    let mut next = Step::new("model:2".into(), StepKind::Model, "Model".into());
    next.thinking = "Next model round.".into();
    trace.steps.push(next);
    let next_round = advance(&context, &trace, 32);
    assert!(contains(&next_round, "Next model round."));
    assert!(!contains(&next_round, "More received text."));
    assert!(context.style().override_font_id.is_none());
}

/// The questions are in the call, and in the results earlier versions saved as well.
#[test]
fn a_question_is_shown_once_with_the_answer_to_it() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    let preferences = crate::domain::settings::Preferences {
        tool_details_expanded: true,
        ..Default::default()
    };
    crate::ui::theme::apply_preferences(&context, preferences);
    let questions = r#""questions":[{"id":"db","question":"Which database?","options":["SQLite","Postgres"]},{"id":"why","question":"Why?"}]"#;
    let answers = r#""answers":[{"id":"db","selected":["SQLite"],"text":""},{"id":"why","selected":[],"text":"No server"}],"skipped":false"#;
    let texts = |output: &egui::FullOutput| -> Vec<String> {
        let texts = output.shapes.iter().filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.job.text.clone()),
            _ => None,
        });
        texts.collect()
    };
    for output in [
        String::new(),
        format!("{{{answers}}}"),
        format!("{{{questions},{answers}}}"),
    ] {
        let mut step = Step::new("tool:1:0".into(), StepKind::Tool, "询问用户".into());
        step.arguments = format!("{{{questions}}}");
        step.output = output;
        let answered = !step.output.is_empty();
        if answered {
            step.finish(StepStatus::Completed, "已收到回答");
        }
        let trace = Trace {
            message: 1,
            request: 1,
            steps: vec![step],
        };
        let shown = texts(&advance(&context, &trace, 32));
        let times = |text: &str| shown.iter().filter(|shown| *shown == text).count();
        for question in ["Which database?", "Why?"] {
            assert_eq!(times(question), 1, "{shown:?}");
        }
        for answer in ["SQLite", "No server"] {
            assert_eq!(times(answer), usize::from(answered), "{shown:?}");
        }
        assert!(!shown.iter().any(|text| text.contains('{')), "{shown:?}");
    }
}

#[test]
fn the_group_summary_counts_in_words_and_skips_empty_counts() {
    let step = |kind| {
        let mut step = Step::new("step".into(), kind, "Step".into());
        step.finish(StepStatus::Completed, "done");
        step
    };
    let tool = step(StepKind::Tool);
    let model = step(StepKind::Model);
    assert_eq!(summary(&[tool.clone(), tool.clone()]), "2 次工具调用");
    // What the model did in between shows in what it wrote and called.
    assert_eq!(
        summary(&[tool.clone(), model.clone(), model.clone()]),
        "1 次工具调用"
    );
    // A step stopped before it finished is not counted as done.
    let mut stopped = tool.clone();
    stopped.status = StepStatus::Stopped;
    let mut failed = tool.clone();
    failed.status = StepStatus::Failed;
    assert_eq!(
        summary(&[failed, stopped.clone(), stopped]),
        "3 次工具调用 · 1 项失败 · 2 项已停止"
    );
    crate::i18n::english_on_this_thread(true);
    let english = [
        summary(std::slice::from_ref(&tool)),
        summary(&[tool.clone(), model.clone()]),
        summary(&[tool.clone(), tool, model.clone(), model]),
    ];
    crate::i18n::english_on_this_thread(false);
    assert_eq!(english, ["1 tool call", "1 tool call", "2 tool calls",]);
}
