use super::*;
use crate::domain::{Message, Role};

struct Harness {
    context: egui::Context,
    message: Message,
    time: f64,
    actions: egui::Rect,
    generation: u64,
    state_id: egui::Id,
}

impl Harness {
    fn new() -> Self {
        let context = egui::Context::default();
        crate::ui::theme::apply(&context);
        egui_extras::install_image_loaders(&context);
        Self {
            context,
            message: Message {
                replay: None,
                attachments: Vec::new(),
                role: Role::Assistant,
                content: "A **bold** answer.".into(),
                reasoning_content: None,
            },
            time: 1.,
            actions: egui::Rect::NOTHING,
            generation: 1,
            state_id: egui::Id::NULL,
        }
    }

    fn frame(
        &mut self,
        streaming: bool,
        busy: bool,
        events: Vec<egui::Event>,
    ) -> (egui::FullOutput, Action) {
        self.frame_receiving(streaming, busy, streaming, events)
    }

    fn frame_receiving(
        &mut self,
        streaming: bool,
        busy: bool,
        receiving: bool,
        events: Vec<egui::Event>,
    ) -> (egui::FullOutput, Action) {
        self.time += 1. / 60.;
        let mut action = Action::None;
        let output = self.context.run(
            egui::RawInput {
                time: Some(self.time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600., 800.),
                )),
                events,
                ..Default::default()
            },
            |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    ui.push_id(self.generation, |ui| {
                        self.state_id = ui.id().with("reply-state");
                        let opacity = assistant_text(
                            ui,
                            Assistant {
                                text: &self.message.content,
                                streaming,
                                receiving,
                            },
                            &mut None,
                        );
                        if !streaming {
                            action = assistant_actions(
                                ui,
                                &self.message.content,
                                None,
                                None,
                                None,
                                None,
                                busy,
                                false,
                                opacity,
                            );
                        }
                        self.actions = egui::Rect::from_min_size(
                            egui::pos2(ui.min_rect().left(), ui.min_rect().bottom() - 24.),
                            egui::vec2(50., 24.),
                        );
                    });
                });
            },
        );
        (output, action)
    }

    fn click(&mut self, index: usize, streaming: bool, busy: bool) -> (egui::FullOutput, Action) {
        let pos = self.actions.left_center() + egui::vec2(12. + index as f32 * 26., 0.);
        self.frame(
            streaming,
            busy,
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
        )
    }
}

#[test]
fn a_reply_says_when_it_was_written_and_how_long_it_took() {
    // 2026-12-14 06:32:05 UTC; the clock is eight hours ahead, as in China.
    let offset = 8 * 3_600;
    let written = Written {
        at: 1_797_229_925_000,
        took: 12_340,
    };
    let now = written.at + 3_600_000;
    assert_eq!(written.label(now, offset), "14:32");
    // The next day, the date comes first; another year, the date alone.
    assert_eq!(written.label(now + 86_400_000, offset), "12-14 14:32");
    assert_eq!(written.label(now + 40 * 86_400_000, offset), "2026-12-14");
    // Days start at midnight on the user's clock, not in UTC: 23:59 UTC on the 13th
    // is the morning of the 14th in China, the same day as the reply.
    let night = Written {
        at: 1_797_206_340_000,
        took: 0,
    };
    assert_eq!(night.label(now, offset), "07:59");
    assert_eq!(night.label(now, 0), "12-13 23:59");
    assert_eq!(
        written.details(offset),
        "写于 2026-12-14 14:32:05，用时 12.3 秒"
    );
    let long = Written {
        took: 185_000,
        ..written
    };
    assert!(long.details(offset).ends_with("用时 3 分 5 秒"));
    let longer = Written {
        took: 3_725_000,
        ..written
    };
    assert!(longer.details(offset).ends_with("用时 1 小时 2 分"));
    crate::i18n::english_on_this_thread(true);
    assert_eq!(
        written.details(offset),
        "Written 2026-12-14 at 14:32:05, took 12.3 s"
    );
    crate::i18n::english_on_this_thread(false);
}

#[test]
fn actions_wait_for_the_last_burst_and_fade_smoothly_for_four_hundred_ms() {
    let mut h = Harness::new();
    h.frame(true, true, vec![]);
    h.message.content.push_str(" A final burst of new words.");
    h.frame(false, false, vec![]);
    let state = h
        .context
        .data(|data| data.get_temp::<ReplyState>(h.state_id))
        .unwrap();
    assert_eq!(state.actions_opacity(h.time), 0.);
    let fade_start = state.settles_at.max(state.finished_at.unwrap());
    h.time = fade_start + 0.2 - 1. / 60.;
    h.frame(false, false, vec![]);
    let state = h
        .context
        .data(|data| data.get_temp::<ReplyState>(h.state_id))
        .unwrap();
    assert!((state.actions_opacity(h.time) - 0.5).abs() < 0.001);
    h.time = fade_start + 0.4;
    h.frame(false, false, vec![]);
    let state = h
        .context
        .data(|data| data.get_temp::<ReplyState>(h.state_id))
        .unwrap();
    assert_eq!(state.actions_opacity(h.time), 1.);
}

fn body(output: &egui::FullOutput) -> &egui::epaint::TextShape {
    output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text.contains("answer") => Some(text),
            _ => None,
        })
        .unwrap()
}

#[test]
fn historical_replies_are_crisp_while_another_request_runs() {
    let mut h = Harness::new();
    let (first, _) = h.frame(false, false, vec![]);
    let (busy, _) = h.frame(false, true, vec![]);
    assert_eq!(
        body(&first).galley.rows[0].visuals.mesh,
        body(&busy).galley.rows[0].visuals.mesh
    );
    let (copied, _) = h.click(0, false, true);
    let (html, text) = crate::platform::copied::take_rich().expect("the reply is copied");
    assert_eq!(text, h.message.content);
    assert_eq!(html, "<p>A <strong>bold</strong> answer.</p>\n");
    assert!(
        !copied
            .platform_output
            .commands
            .iter()
            .any(|command| matches!(command, egui::OutputCommand::CopyText(_))),
        "plain text copied over the formatted copy"
    );
    assert_eq!(h.click(1, false, true).1, Action::None);
}

#[test]
fn live_reply_has_a_caret_then_enables_copy_and_retry() {
    let mut h = Harness::new();
    let (live, _) = h.frame(true, true, vec![]);
    assert!(live.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Rect(rect) if rect.rect.size() == egui::vec2(2., 12.))));
    assert_eq!(h.click(1, true, true).1, Action::None);
    assert!(h.click(0, true, true).0.platform_output.commands.is_empty());
    h.frame(false, false, vec![]);
    h.time += 1.;
    let (done, _) = h.frame(false, false, vec![]);
    assert!(!done.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Rect(rect) if rect.rect.size() == egui::vec2(2., 12.))));
    assert_eq!(h.click(1, false, false).1, Action::Retry);
    assert_eq!(h.click(2, false, false).1, Action::Branch);
    let mut old = serde_json::to_value(&h.message).unwrap();
    old["feedback"] = serde_json::json!("positive");
    let restored = serde_json::from_value::<Message>(old).unwrap();
    assert_eq!(restored.content, h.message.content);
    assert!(
        serde_json::to_value(restored)
            .unwrap()
            .get("feedback")
            .is_none()
    );
}

fn has_caret(output: &egui::FullOutput) -> bool {
    output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Rect(rect) if rect.rect.size() == egui::vec2(2., 12.)))
}

#[test]
fn reply_caret_blinks_during_continuous_output_and_hides_when_output_pauses() {
    let mut h = Harness::new();
    assert!(has_caret(&h.frame(true, true, vec![]).0));
    let started = h.time;
    for (elapsed, visible) in [
        (0.2, true),
        (0.4, true),
        (0.6, false),
        (0.8, false),
        (1.05, true),
    ] {
        h.time = started + elapsed - 1. / 60.;
        h.message.content.push_str(" More text.");
        assert_eq!(has_caret(&h.frame(true, true, vec![]).0), visible);
    }
    h.time += 1.3;
    assert!(!has_caret(&h.frame(true, true, vec![]).0));
    // Tool-result separators are not a new text burst.
    h.message.content.push_str("\n\n");
    assert!(!has_caret(&h.frame(true, true, vec![]).0));
    h.message.content.push_str("Continued reply.");
    assert!(has_caret(&h.frame(true, true, vec![]).0));
    assert!(!has_caret(&h.frame(false, false, vec![]).0));
}

#[test]
fn reply_caret_disappears_between_model_and_tool_phases_without_finishing_the_run() {
    let mut h = Harness::new();
    assert!(has_caret(&h.frame(true, true, vec![]).0));
    assert!(!has_caret(&h.frame_receiving(true, true, false, vec![]).0));
    h.message.content.push_str("\n\n");
    assert!(!has_caret(&h.frame_receiving(true, true, false, vec![]).0));
    // A new model phase must wait for new text before showing a caret.
    assert!(!has_caret(&h.frame(true, true, vec![]).0));
    h.message.content.push_str("A new model turn.");
    assert!(has_caret(&h.frame(true, true, vec![]).0));
}

#[test]
fn appended_text_animates_once_and_retry_has_a_fresh_stream_identity() {
    let mut h = Harness::new();
    h.frame(true, true, vec![]);
    h.time += 1.;
    let (settled, _) = h.frame(true, true, vec![]);
    h.message.content.push_str(" More words.");
    let (appended, _) = h.frame(true, true, vec![]);
    let a = &body(&settled).galley.rows[0].visuals.mesh.vertices[..4];
    let b = &body(&appended).galley.rows[0].visuals.mesh.vertices[..4];
    for (a, b) in a.iter().zip(b) {
        assert_eq!(a.pos, b.pos);
        assert_eq!(a.uv, b.uv);
        assert_eq!(a.color, b.color);
    }
    h.time += 1.;
    let (crisp, _) = h.frame(false, false, vec![]);
    h.generation += 1;
    let (retry, _) = h.frame(true, true, vec![]);
    assert_eq!(
        body(&retry).galley.num_vertices,
        body(&crisp).galley.num_vertices
    );
    assert_eq!(body(&retry).opacity_factor, 0.);
    assert_eq!(body(&crisp).opacity_factor, 1.);
}

#[test]
fn picking_another_model_under_a_reply_asks_to_write_it_again_with_that_model() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    let choices = vec!["gpt-a".to_owned(), "gpt-b".to_owned()];
    let mut time = 0.;
    let mut frame = |events: Vec<egui::Event>| {
        time += 1. / 60.;
        let mut action = Action::None;
        let output = context.run(
            egui::RawInput {
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600., 400.),
                )),
                events,
                ..Default::default()
            },
            |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    action = assistant_actions(
                        ui,
                        "answer",
                        Some(ReplyModel {
                            name: "gpt-a",
                            choices: &choices,
                        }),
                        None,
                        None,
                        None,
                        false,
                        false,
                        1.,
                    );
                });
            },
        );
        (output, action)
    };
    let center = |output: &egui::FullOutput, label: &str| {
        output
            .shapes
            .iter()
            .rev()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == label => {
                    Some(text.pos + text.galley.size() / 2.)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {label}"))
    };
    let click = |pos: egui::Pos2| {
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
        ]
    };
    let (output, _) = frame(vec![]);
    let (_, action) = frame(click(center(&output, "gpt-a")));
    assert_eq!(action, Action::None);
    // Closing the menu on the checked row writes nothing again.
    let (output, _) = frame(vec![]);
    let (_, action) = frame(click(center(&output, "gpt-a")));
    assert_eq!(action, Action::None);
    let (output, _) = frame(vec![]);
    let (_, action) = frame(click(center(&output, "gpt-a")));
    assert_eq!(action, Action::None);
    let (output, _) = frame(vec![]);
    let (_, action) = frame(click(center(&output, "gpt-b")));
    assert_eq!(action, Action::RetryWith("gpt-b".into()));
}

#[test]
fn a_reply_that_only_took_steps_keeps_undo_and_regenerate_but_not_copy() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    context.enable_accesskit();
    let output = context.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(600., 400.),
            )),
            ..Default::default()
        },
        |context| {
            egui::CentralPanel::default().show(context, |ui| {
                assistant_actions(ui, "", None, None, None, None, false, true, 1.);
            });
        },
    );
    let labels: Vec<String> = output
        .platform_output
        .accesskit_update
        .as_ref()
        .expect("accessibility tree")
        .nodes
        .iter()
        .filter_map(|(_, node)| node.label().map(str::to_owned))
        .collect();
    let labels = format!("{labels:?}");
    assert!(
        labels.contains("Undo file changes") || labels.contains("撤销文件改动"),
        "{labels}"
    );
    assert!(
        labels.contains("重新生成") || labels.contains("Regenerate"),
        "{labels}"
    );
    assert!(
        !labels.contains("复制") && !labels.contains("Copy"),
        "{labels}"
    );
    assert!(
        !labels.contains("编辑回复") && !labels.contains("Edit reply"),
        "{labels}"
    );
}

#[test]
fn a_reply_shows_its_tokens_and_cost_with_the_details_on_hover() {
    use crate::domain::execution::Usage;
    let spend = Spend {
        usage: Usage {
            input: 12_000,
            cached: 8_000,
            cache_write: 3_000,
            output: 340,
            charged: None,
        },
        cost: Some(0.0123),
        estimated: true,
    };
    assert_eq!(spend.label(), "12.3K tokens · $0.012");
    let details = spend.details();
    assert!(details.contains("12000") && details.contains("340"));
    assert!(details.contains("8000（66%）来自缓存，3000 写入缓存"));
    assert!(details.contains("models.dev"));
    let unpriced = Spend {
        cost: None,
        ..spend
    };
    assert_eq!(unpriced.label(), "12.3K tokens");
    assert_eq!(
        unpriced.chat_total(),
        "本对话累计 12340 tokens。输入的 66% 来自缓存。"
    );
    assert_eq!(
        spend.chat_total(),
        "本对话累计 12340 tokens，约 $0.012。输入的 66% 来自缓存。"
    );
    assert!(!unpriced.details().contains("models.dev"));
    // What the service said it charged is no estimate.
    let charged = Spend {
        estimated: false,
        ..spend
    };
    assert!(!charged.details().contains("models.dev"));
    assert!(charged.details().contains("$0.012，由服务商报告"));
    // Without a cache nothing is said of one.
    let plain = Spend {
        usage: Usage {
            input: 12_000,
            output: 340,
            ..Default::default()
        },
        ..spend
    };
    assert_eq!(plain.chat_total(), "本对话累计 12340 tokens，约 $0.012。");
    assert!(!plain.details().contains("缓存"));
    for (cost, shown) in [
        (0., "$0"),
        (0.00004, "<$0.0001"),
        (0.0042, "$0.0042"),
        (0.123, "$0.123"),
        (12.345, "$12.35"),
    ] {
        assert_eq!(dollars(cost), shown);
    }
}
