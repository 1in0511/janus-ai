use super::*;
use crate::ui::theme;

fn bars(output: &egui::FullOutput, color: egui::Color32) -> Vec<egui::Rect> {
    output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::LineSegment { points, stroke }
                if points[0].x == points[1].x && stroke.color == color =>
            {
                Some(egui::Rect::from_two_pos(points[0], points[1]).expand(stroke.width / 2.))
            }
            _ => None,
        })
        .collect()
}

fn text<'a>(output: &'a egui::FullOutput, prefix: &str) -> &'a egui::epaint::TextShape {
    output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text.starts_with(prefix) => Some(text),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing quote text: {prefix}"))
}

fn render(context: &egui::Context, source: &str, width: f32, streaming: bool) -> egui::FullOutput {
    context.run(
        egui::RawInput {
            time: Some(context.input(|input| input.time) + 0.2),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 1600.),
            )),
            ..Default::default()
        },
        |context| {
            egui::CentralPanel::default().show(context, |ui| {
                streaming_message(ui, source, streaming, &mut None);
            });
        },
    )
}

#[test]
fn each_quote_has_one_themed_bar_with_a_gap_from_all_its_paragraphs_and_nested_content() {
    let source = "Before quote.\n\n> First quoted paragraph that wraps across multiple lines on a narrow window.\n>\n> Second quoted paragraph.\n>\n> > Nested quote body.\n>\n> Last quoted paragraph.\n\nAfter quote.";
    {
        let context = egui::Context::default();
        theme::apply(&context);
        for width in [240., 600.] {
            let output = render(&context, source, width, false);
            let mut rules = bars(&output, theme::palette(&context).border);
            assert_eq!(rules.len(), 2, "one bar per quote, including nested quotes");
            rules.sort_by(|a, b| a.left().total_cmp(&b.left()));
            let outer = rules[0];
            let inner = rules[1];
            for prefix in ["First quoted", "Second quoted", "Last quoted"] {
                let paragraph = text(&output, prefix);
                assert!(
                    paragraph.pos.x - outer.right() >= 10.,
                    "bar overlaps {prefix}"
                );
                assert!(outer.top() <= paragraph.pos.y);
                assert!(outer.bottom() >= paragraph.pos.y + paragraph.galley.size().y);
            }
            let nested = text(&output, "Nested quote");
            assert!(nested.pos.x - inner.right() >= 10.);
            assert!(inner.left() > outer.right());
            assert!(inner.top() >= outer.top() && inner.bottom() <= outer.bottom());
            assert_eq!(
                text(&output, "Before quote").pos.x,
                text(&output, "After quote").pos.x
            );
        }
    }
}

#[test]
fn a_growing_streamed_quote_keeps_the_bar_outside_wrapped_text_after_resizing() {
    let context = egui::Context::default();
    theme::apply(&context);
    for source in [
        "> Streaming quote",
        "> Streaming quote with **bold** and a second line.  \n> More content that must wrap when the window narrows.",
    ] {
        for width in [600., 220., 480.] {
            let output = render(&context, source, width, true);
            let rules = bars(&output, theme::palette(&context).border);
            assert_eq!(rules.len(), 1);
            let paragraph = text(&output, "Streaming quote");
            for row in &paragraph.galley.rows {
                assert!(paragraph.pos.x + row.rect.left() - rules[0].right() >= 10.);
                assert!(paragraph.pos.x + row.rect.right() <= width - 8.);
            }
        }
    }
}

#[test]
fn a_github_alert_keeps_its_label_and_colours_its_bar() {
    let context = egui::Context::default();
    theme::apply(&context);
    let source = "> [!WARNING]\n> Deleting is permanent.\n\n> A plain quote.";
    render(&context, source, 600., false);
    let output = render(&context, source, 600., false);
    let title = text(&output, "警告");
    let body = text(&output, "Deleting is permanent.");
    assert!(title.pos.y < body.pos.y);
    assert!(output.shapes.iter().all(|shape| !matches!(
        &shape.shape,
        egui::Shape::Text(text) if text.galley.job.text.contains("[!WARNING]")
    )));
    let warning = context.style().visuals.warn_fg_color;
    assert_eq!(bars(&output, warning).len(), 1);
    assert_eq!(bars(&output, theme::palette(&context).border).len(), 1);
}
