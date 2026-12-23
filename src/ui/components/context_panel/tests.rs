use super::*;
use crate::domain::Settings;

fn usage() -> ContextUsage {
    let part = |content, count, tokens| Part {
        content,
        tokens,
        count,
    };
    let parts = [
        part(Content::Tools, 21, 6_000),
        part(Content::Instructions, 1, 2_000),
        part(Content::Earlier, 0, 0),
        part(Content::Lines, 41, 2_400),
        part(Content::Picked, 1, 900),
        part(Content::Request, 1, 300),
        part(Content::Steps, 7, 9_300),
    ];
    ContextUsage::new(&Settings::default(), 21_345, UsageSource::Reported)
        .with_frame(Frame::new(48, parts))
}

fn steps() -> Vec<Step> {
    [(4_000, 0), (9_000, 3_900), (20_900, 18_800)]
        .into_iter()
        .map(|(input, cached)| {
            let mut step = Step::new("model".into(), StepKind::Model, "Model".into());
            step.usage = Some(Usage {
                input,
                cached,
                output: 445,
                ..Default::default()
            });
            step
        })
        .collect()
}

/// The meter at the bottom of a window `width` wide, with the texts drawn.
fn draw(
    context: &egui::Context,
    width: f32,
    usage: &ContextUsage,
    events: Vec<egui::Event>,
) -> (bool, Vec<(String, egui::Rect)>, egui::FullOutput) {
    let steps = steps();
    let mut sent = false;
    let output = context.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 640.),
            )),
            events,
            ..Default::default()
        },
        |context| {
            egui::CentralPanel::default().show(context, |ui| {
                ui.add_space(560.);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    sent = meter(
                        ui,
                        &Context {
                            usage,
                            window: 200_000,
                            steps: &steps,
                            last_cost: Some(0.0021),
                            spend: Some(Spend {
                                usage: Usage {
                                    input: 33_900,
                                    cached: 22_700,
                                    output: 1_335,
                                    ..Default::default()
                                },
                                cost: Some(0.02),
                                estimated: true,
                            }),
                            sent: true,
                        },
                    );
                });
            });
        },
    );
    let texts = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some((
                text.galley.text().to_owned(),
                text.galley.rect.translate(text.pos.to_vec2()),
            )),
            _ => None,
        })
        .collect();
    (sent, texts, output)
}

fn click(at: egui::Pos2) -> Vec<egui::Event> {
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    vec![egui::Event::PointerMoved(at), button(true), button(false)]
}

#[test]
fn the_meter_opens_a_panel_that_says_what_the_last_call_held() {
    for width in [360., 1100.] {
        let context = egui::Context::default();
        theme::apply(&context);
        let usage = usage();
        let find = |texts: &[(String, egui::Rect)], wanted: &str| {
            (texts.iter())
                .find(|(text, _)| text.contains(wanted))
                .map(|(_, rect)| *rect)
                .unwrap_or_else(|| panic!("{wanted} is not in {texts:?}"))
        };
        draw(&context, width, &usage, vec![]);
        let (_, texts, _) = draw(&context, width, &usage, vec![]);
        assert_eq!(texts.len(), 1, "{texts:?}");
        let label = find(&texts, "21.3K / 200K");
        draw(&context, width, &usage, click(label.center()));
        draw(&context, width, &usage, vec![]);
        let (_, mut texts, mut output) = draw(&context, width, &usage, vec![]);
        for wanted in [
            "21.3K tokens",
            "11%",
            "21 个工具的说明",
            "41 个较早的步骤，各一行",
            "1 个较早的步骤，全文",
            "最近 7 个步骤，全文",
            "18.8K 来自缓存（90%） · 2.1K 新输入 · 445 输出 · $0.0021",
            "本对话累计",
        ] {
            let rect = find(&texts, wanted);
            assert!(
                rect.left() >= 0. && rect.right() <= width,
                "{wanted}: {rect:?}"
            );
        }
        // Parts that hold nothing are not listed.
        assert!(!texts.iter().any(|(text, _)| text.contains("之前的请求")));
        // Once it has faded in, nothing moves in it by itself.
        for _ in 0..30 {
            (_, texts, output) = draw(&context, width, &usage, vec![]);
        }
        let wait = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        assert!(wait > std::time::Duration::from_secs(1), "{wait:?}");
        let link = find(&texts, "查看发给模型的内容").center();
        let (sent, ..) = draw(&context, width, &usage, click(link));
        assert!(sent);
        draw(&context, width, &usage, vec![]);
        let (_, texts, _) = draw(&context, width, &usage, vec![]);
        assert_eq!(texts.len(), 1, "it closes: {texts:?}");
    }
}

#[test]
fn a_chat_that_folds_never_warns_of_its_window_and_one_that_does_not_does() {
    let warned = |usage: &ContextUsage| {
        let context = egui::Context::default();
        theme::apply(&context);
        draw(&context, 900., usage, vec![]);
        let (_, _, output) = draw(&context, 900., usage, vec![]);
        let error = theme::palette(&context).error_text();
        output.shapes.iter().any(|shape| match &shape.shape {
            egui::Shape::Text(text) => {
                let sections = &text.galley.job.sections;
                sections.iter().any(|section| section.format.color == error)
            }
            _ => false,
        })
    };
    let full = ContextUsage::new(&Settings::default(), 190_000, UsageSource::Reported);
    assert!(warned(&full));
    let folds = full.with_frame(usage().frame.unwrap());
    assert!(!warned(&folds));
}
