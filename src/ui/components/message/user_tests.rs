use super::*;
use crate::ui::theme;

fn render(
    context: &egui::Context,
    text: &str,
    attachments: &[crate::domain::attachment::Attachment],
    width: f32,
) -> (egui::FullOutput, egui::Rect) {
    let mut bounds = egui::Rect::NOTHING;
    let output = context.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 900.),
            )),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                bounds = ui.available_rect_before_wrap();
                user_with_attachments(ui, text, attachments, None);
            });
        },
    );
    (output, bounds)
}
fn bubble(output: &egui::FullOutput, context: &egui::Context) -> egui::Rect {
    output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Rect(rect)
                if rect.fill == theme::palette(context).input && rect.corner_radius.nw == 22 =>
            {
                Some(rect.rect)
            }
            _ => None,
        })
        .expect("sent message bubble")
}

#[test]
fn user_bubbles_fit_text_and_remain_right_aligned_when_resizing() {
    let context = egui::Context::default();
    theme::apply(&context);
    egui_extras::install_image_loaders(&context);
    for width in [600., 280., 900.] {
        for text in ["Hi", "你好", "one\ntwo", "a slightly longer message"] {
            let (output, bounds) = render(&context, text, &[], width);
            let rect = bubble(&output, &context);
            let text_rect = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(shape) if shape.galley.job.text == text => {
                        Some(egui::Rect::from_min_size(shape.pos, shape.galley.size()))
                    }
                    _ => None,
                })
                .unwrap();
            assert!(
                (rect.width() - text_rect.width() - 32.).abs() < 1.,
                "{text:?}: bubble {rect:?}, text {text_rect:?}"
            );
            assert!(
                (rect.right() - bounds.right()).abs() < 1.,
                "{text:?} must stay right aligned"
            );
            assert!(rect.left() >= bounds.left() - 1.);
        }
        for text in ["长消息内容".repeat(100), "abcdefghijklmnop".repeat(100)] {
            let (output, bounds) = render(&context, &text, &[], width);
            let rect = bubble(&output, &context);
            assert!(rect.width() <= 448.5);
            assert!(rect.left() >= bounds.left() - 1.);
            assert!((rect.right() - bounds.right()).abs() < 1.);
        }
    }
}

#[test]
fn attachments_set_only_the_width_they_need_and_keep_overflow_inside_the_bubble() {
    let context = egui::Context::default();
    theme::apply(&context);
    egui_extras::install_image_loaders(&context);
    let attachments: Vec<_> = (0..5)
        .map(|index| crate::domain::attachment::Attachment {
            id: format!("attachment-{index}"),
            name: format!("document-{index}.txt"),
            media_type: "text/plain".into(),
            ..Default::default()
        })
        .collect();
    for width in [280., 600.] {
        for count in [1, 2, 5] {
            let (output, bounds) = render(&context, "Hi", &attachments[..count], width);
            let rect = bubble(&output, &context);
            let expected = super::super::attachments::natural_width(&context, count)
                .min((bounds.width() - 32.).min(416.))
                + 32.;
            assert!((rect.width() - expected).abs() < 1.);
            assert!((rect.right() - bounds.right()).abs() < 1.);
            assert!(rect.left() >= bounds.left() - 1.);
            for shape in &output.shapes {
                if let egui::Shape::Rect(card) = &shape.shape {
                    if card.fill == theme::palette(&context).main && card.corner_radius.nw == 8 {
                        let visible = card.rect.intersect(shape.clip_rect);
                        if visible.is_positive() {
                            assert!(
                                rect.contains_rect(visible),
                                "width {width}, attachments {count}: bubble {rect:?}, visible card {visible:?}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn a_sent_message_can_be_copied() {
    let context = egui::Context::default();
    theme::apply(&context);
    egui_extras::install_image_loaders(&context);
    let text = "Copy me, please";
    let frame = |events: Vec<egui::Event>| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600., 400.),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    user_with_attachments(ui, text, &[], None);
                });
            },
        )
    };
    context.enable_accesskit();
    let output = frame(vec![]);
    let copy = output
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find_map(|(_, node)| {
            (node.label() == Some("复制消息"))
                .then(|| node.bounds())
                .flatten()
        })
        .map(|bounds| {
            egui::pos2(
                ((bounds.x0 + bounds.x1) / 2.) as f32,
                ((bounds.y0 + bounds.y1) / 2.) as f32,
            )
        })
        .expect("a copy button");
    let output = frame(vec![
        egui::Event::PointerMoved(copy),
        egui::Event::PointerButton {
            pos: copy,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        },
        egui::Event::PointerButton {
            pos: copy,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        },
    ]);
    assert!(
        output.platform_output.commands.iter().any(
            |command| matches!(command, egui::OutputCommand::CopyText(copied) if copied == text)
        )
    );
}
