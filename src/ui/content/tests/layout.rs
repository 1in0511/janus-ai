use super::*;

#[test]
fn reading_preferences_apply_to_prose_and_code_even_inside_compact_trace_typography() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    crate::ui::theme::apply_preferences(
        &context,
        crate::domain::settings::Preferences {
            font_size: 20.,
            code_font_size: 18.,
            line_spacing: 1.9,
            ..Default::default()
        },
    );
    let output = context.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900., 650.),
            )),
            ..Default::default()
        },
        |context| {
            egui::CentralPanel::default().show(context, |ui| {
                message(ui, "Reading fixture", &mut None);
                ui.scope(|ui| {
                    ui.style_mut().override_font_id = Some(egui::FontId::proportional(12.5));
                    code(ui, "let fixture = 1;", "rust", None, &mut None);
                });
            });
        },
    );
    let find = |value: &str| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == value => Some(&text.galley),
                _ => None,
            })
            .unwrap()
    };
    assert!(
        find("Reading fixture")
            .job
            .sections
            .iter()
            .all(|s| s.format.font_id.size == 20.)
    );
    assert!(
        find("let fixture = 1;")
            .job
            .sections
            .iter()
            .all(|s| s.format.font_id.size == 18.
                && s.format.font_id.family == egui::FontFamily::Monospace)
    );
}
use crate::ui::{layout::centered, theme};

fn reply_frame(
    context: &egui::Context,
    source: &str,
    animate: bool,
    width: f32,
) -> egui::scroll_area::ScrollAreaOutput<()> {
    let mut area = None;
    let _ = context.run(
        egui::RawInput {
            time: Some(context.input(|input| input.time) + 1. / 60.),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 800.),
            )),
            ..Default::default()
        },
        |context| {
            egui::CentralPanel::default().show(context, |ui| {
                area = Some(crate::ui::layout::scroll::show(
                    ui,
                    "reply-layout",
                    egui::ScrollArea::vertical().auto_shrink([false, false]),
                    |ui| {
                        egui::Frame::NONE
                            .inner_margin(egui::Margin::symmetric(24, 0))
                            .show(ui, |ui| {
                                centered(ui, theme::CONTENT_WIDTH, |ui| {
                                    streaming_message(ui, source, animate, &mut None);
                                });
                            });
                    },
                ));
            });
        },
    );
    area.unwrap()
}

#[test]
fn long_replies_wrap_inside_the_page_during_streaming_and_window_resizing() {
    let cases = [
        (
            "paragraph",
            format!("ReplyBoundary {}", "long answer text ".repeat(120)),
        ),
        ("chinese", "长回复应该在消息区域内换行。".repeat(120)),
        (
            "unbroken",
            format!("ReplyBoundary{}", "abcdefghij".repeat(120)),
        ),
        (
            "list",
            format!("- ReplyBoundary {}", "list item text ".repeat(120)),
        ),
        (
            "nested-list",
            format!(
                "- Parent\n  - ReplyBoundary {}",
                "nested item text ".repeat(120)
            ),
        ),
        (
            "quote",
            format!("> ReplyBoundary {}", "quoted answer ".repeat(120)),
        ),
        (
            "definition",
            format!("ReplyBoundary term\n: {}", "definition text ".repeat(120)),
        ),
        (
            "footnote",
            format!(
                "ReplyBoundary reference[^1]\n\n[^1]: {}",
                "footnote text ".repeat(120)
            ),
        ),
        (
            "code",
            format!("```text\nReplyBoundary{}\n```", "abcdefghij".repeat(120)),
        ),
        (
            "table",
            format!(
                "|{}|\n|{}|\n|{}|",
                ["ReplyBoundary column"; 10].join("|"),
                ["---"; 10].join("|"),
                vec!["long table cell ".repeat(12); 10].join("|")
            ),
        ),
    ];
    let mut overflow = Vec::new();
    for (name, source) in cases {
        let source = format!(
            "{source}\n\nReplyBoundary following paragraph {}",
            "more reply text ".repeat(60)
        );
        for animate in [false, true] {
            let context = egui::Context::default();
            theme::apply(&context);
            #[cfg(target_os = "macos")]
            {
                crate::ui::layout::scroll::enable_native(&context, true);
                crate::ui::layout::scroll::reserve_native_width(&context, 15.);
            }
            for width in [1000., 600., 360., 900.] {
                let area = reply_frame(&context, &source, animate, width);
                if area.content_size.x > area.inner_rect.width() + 0.5 {
                    overflow.push(format!(
                        "{name}, animate={animate}, width={width}: content={}, viewport={}",
                        area.content_size.x,
                        area.inner_rect.width()
                    ));
                }
            }
        }
    }
    assert!(overflow.is_empty(), "{}", overflow.join("\n"));
}

#[test]
fn a_formula_or_picture_on_a_line_of_its_own_leaves_no_empty_rows_around_it() {
    for source in [
        "Result:\n\\[\nx = \\frac{a}{b}\n\\]\nso x is small.",
        "Result:\n$$\nx = 1\n$$\nso x is small.",
        "Result:\n![chart](missing-chart.png)\nso x is small.",
    ] {
        let context = egui::Context::default();
        frame(&context, source, vec![]);
        let (output, _) = frame(&context, source, vec![]);
        let texts: Vec<String> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.job.text.clone()),
                _ => None,
            })
            .collect();
        assert!(
            texts.iter().any(|text| text == "Result:"),
            "{source:?}: {texts:?}"
        );
        assert!(
            texts.iter().any(|text| text == "so x is small."),
            "{source:?}: {texts:?}"
        );
    }
}

#[test]
fn an_html_block_leaves_no_empty_rows() {
    let y = |source: &str, label: &str| {
        let context = egui::Context::default();
        frame(&context, source, vec![]);
        position(&frame(&context, source, vec![]).0, label).y
    };
    let plain = y("Before\n\nAfter", "After");
    let commented = y("Before\n\n<!-- note -->\n\nAfter", "After");
    assert!((commented - plain).abs() < 1., "{commented} {plain}");
    let centered = y("<center>Centered</center>\n\nAfter", "After");
    assert!((centered - y("Centered\n\nAfter", "After")).abs() < 1.);
}
