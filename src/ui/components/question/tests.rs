use super::*;
use egui::{Event, Modifiers, Pos2, Rect, Vec2};
use serde_json::json;

struct Harness {
    context: egui::Context,
    form: QuestionForm,
    size: Vec2,
    time: f64,
}

impl Harness {
    fn new(prompt: serde_json::Value, size: Vec2) -> Self {
        let context = egui::Context::default();
        theme::apply(&context);
        Self {
            context,
            form: QuestionForm::new(serde_json::from_value(prompt).unwrap()),
            size,
            time: 0.,
        }
    }

    fn frame(&mut self, events: Vec<Event>) -> (egui::FullOutput, Action) {
        let mut action = Action::None;
        self.time += 1. / 60.;
        let output = self.context.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
                time: Some(self.time),
                events,
                ..Default::default()
            },
            |context| {
                egui::CentralPanel::default().show(context, |_| {});
                action = show(context, egui::Id::new("sheet-test"), &mut self.form);
            },
        );
        (output, action)
    }

    fn settle(&mut self) -> egui::FullOutput {
        let mut output = self.frame(vec![]).0;
        for _ in 0..20 {
            output = self.frame(vec![]).0;
        }
        output
    }

    fn rect(&self) -> Rect {
        self.context
            .memory(|memory| memory.area_rect(memory.top_modal_layer().unwrap().id))
            .unwrap()
    }
}

fn text_rect(output: &egui::FullOutput, label: &str) -> Rect {
    output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == label => {
                Some(Rect::from_min_size(text.pos, text.galley.size()))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing {label}"))
}

fn click(pos: Pos2) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
        Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        },
    ]
}

#[test]
fn question_sheet_slides_up_and_sizes_to_short_content() {
    let mut harness = Harness::new(
        json!({"questions":[{"id":"lang", "question":"Language?", "options":["Rust", "Python"]}]}),
        egui::vec2(900., 650.),
    );
    harness.frame(vec![]);
    harness.frame(vec![]);
    let opening = harness.rect();
    for _ in 0..5 {
        harness.frame(vec![]);
    }
    let moving = harness.rect();
    assert!(moving.top() < opening.top());
    harness.settle();
    let final_rect = harness.rect();
    assert!(final_rect.top() < moving.top());
    assert!((final_rect.bottom() - 634.).abs() < 1., "{final_rect:?}");
    assert!((final_rect.width() - 600.).abs() < 1., "{final_rect:?}");
    assert!(final_rect.height() < 360., "{final_rect:?}");
}

#[test]
fn long_question_sheet_scrolls_without_moving_footer_or_overflowing_small_windows() {
    let questions: Vec<_> = (0..4)
        .map(|index| json!({"id":index.to_string(), "question":"Explain the preferred implementation. ".repeat(12), "options":["First", "Second"]}))
        .collect();
    let mut harness = Harness::new(json!({"questions":questions}), egui::vec2(320., 360.));
    let output = harness.settle();
    let rect = harness.rect();
    assert!(rect.left() >= 15. && rect.right() <= 305., "{rect:?}");
    assert!(rect.top() >= 15. && rect.bottom() <= 345., "{rect:?}");
    let submit = text_rect(&output, "提交回答");
    let skip = text_rect(&output, "跳过问题");
    assert!(rect.contains_rect(submit));
    assert!(rect.contains_rect(skip));
    let before = text_rect(&output, &harness.form.prompt.questions[0].question);
    harness.frame(vec![
        Event::PointerMoved(egui::pos2(160., 180.)),
        Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0., -180.),
            modifiers: Modifiers::NONE,
        },
    ]);
    let output = harness.frame(vec![]).0;
    assert_eq!(text_rect(&output, "提交回答"), submit);
    let after = text_rect(&output, &harness.form.prompt.questions[0].question);
    assert!(after.top() < before.top());
}

#[test]
fn choices_free_text_and_explicit_skip_work_inside_the_sheet() {
    let mut harness = Harness::new(
        json!({"questions":[{"id":"features", "question":"Features?", "multiple":true, "options":["Files", "Terminal"]}]}),
        egui::vec2(900., 650.),
    );
    let mut output = harness.settle();
    for label in ["Files", "Terminal", "Files"] {
        output = harness.frame(click(text_rect(&output, label).center())).0;
    }
    assert_eq!(harness.form.answers[0].selected, ["Terminal"]);
    let input = text_rect(&output, "补充说明或填写自己的回答").center();
    harness.frame(click(input));
    harness.frame(vec![Event::Text("Also run checks".into())]);
    assert_eq!(harness.form.answers[0].text, "Also run checks");
    let (_, action) = harness.frame(click(egui::pos2(10., 10.)));
    assert!(action == Action::None);
    let (_, action) = harness.frame(vec![Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    assert!(action == Action::None);
    output = harness.frame(vec![]).0;
    let (_, action) = harness.frame(click(text_rect(&output, "跳过问题").center()));
    assert!(action == Action::Skip);
}

#[test]
fn an_approval_shows_the_call_and_decides_in_one_click() {
    let prompt = QuestionPrompt {
        questions: vec![crate::domain::question::Question {
            id: "approval".into(),
            question: "运行命令 · npm test\n\n{\n  \"command\": \"npm test\"\n}".into(),
            options: ["允许", "本次请求中都允许", "本对话中都允许此工具", "拒绝"]
                .map(String::from)
                .into(),
            multiple: false,
        }],
        approval: true,
    };
    let mut harness = Harness::new(json!({"questions":[]}), egui::vec2(900., 650.));
    harness.form = QuestionForm::new(prompt);
    let output = harness.settle();
    text_rect(&output, "需要你的确认");
    text_rect(&output, "运行命令 · npm test");
    assert!(
        output.shapes.iter().all(|shape| !matches!(&shape.shape,
            egui::Shape::Text(text) if text.galley.job.text == "提交回答")),
        "an approval has no submit button"
    );
    let decline = text_rect(&output, "拒绝").center();
    let (_, action) = harness.frame(click(decline));
    assert!(action == Action::Submit);
    assert_eq!(harness.form.reply().answers[0].selected, ["拒绝"]);
    let output = harness.settle();
    let allow = text_rect(&output, "允许").center();
    harness.frame(click(allow));
    assert_eq!(harness.form.reply().answers[0].selected, ["允许"]);
}

#[test]
fn every_approval_choice_fits_in_the_narrowest_window() {
    crate::i18n::english_on_this_thread(true);
    {
        let options = [
            "Allow",
            "Allow for this request",
            "Allow this tool for this chat",
            "Decline",
        ];
        let prompt = QuestionPrompt {
            questions: vec![crate::domain::question::Question {
                id: "approval".into(),
                question: "Run command · npm test".into(),
                options: options.map(String::from).into(),
                multiple: false,
            }],
            approval: true,
        };
        let size = crate::storage::window::MIN_SIZE;
        let mut harness = Harness::new(json!({"questions":[]}), egui::vec2(size[0], size[1]));
        harness.form = QuestionForm::new(prompt);
        let output = harness.settle();
        for option in options {
            let rect = text_rect(&output, option);
            assert!(
                rect.left() >= 0. && rect.right() <= size[0],
                "{option} at {rect:?}"
            );
        }
    }
    crate::i18n::english_on_this_thread(false);
}

#[test]
fn an_answer_pasted_past_the_limit_says_the_rest_was_left_out() {
    let mut harness = Harness::new(
        json!({"questions":[{"id":"log", "question":"Paste the log?", "options":[]}]}),
        egui::vec2(320., 360.),
    );
    let output = harness.settle();
    let note = "回答最多 16000 个字符，超出的部分没有放进来。";
    let notes = |output: &egui::FullOutput| {
        output
            .shapes
            .iter()
            .filter(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == note))
            .count()
    };
    assert_eq!(notes(&output), 0);
    harness.frame(click(text_rect(&output, "填写回答").center()));
    harness.frame(vec![Event::Paste("x".repeat(20_000))]);
    let output = harness.frame(vec![]).0;
    assert_eq!(
        harness.form.answers[0].text.chars().count(),
        MAX_ANSWER_CHARS
    );
    assert_eq!(notes(&output), 1);
    // However long the answer, the sheet stays in the window with its buttons.
    let output = harness.settle();
    let rect = harness.rect();
    assert!(rect.top() >= 15. && rect.bottom() <= 345., "{rect:?}");
    assert!(rect.contains_rect(text_rect(&output, "提交回答")));
    assert!(rect.contains_rect(text_rect(&output, note)));
}
