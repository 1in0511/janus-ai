use super::*;
use crate::ui::theme::{self, CONTENT_LINE, FONT_SIZE, TRACE_BODY_FONT_SIZE};

fn text<'a>(output: &'a egui::FullOutput, prefix: &str) -> &'a egui::epaint::TextShape {
    output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text.starts_with(prefix) => Some(text),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing Markdown content: {prefix}"))
}

#[test]
fn tasks_in_a_numbered_list_keep_their_numbers() {
    // The box took the number's place, so the steps of a plan lost their order.
    let context = egui::Context::default();
    theme::apply(&context);
    let (output, _) = content_frame(&context, vec![], |ui, preview| {
        message(ui, "1. [ ] First step\n2. [x] Second step", preview);
    });
    let number = text(&output, "1.");
    let step = text(&output, "First step");
    assert!(
        step.pos.x > number.pos.x + number.galley.size().x + 12.,
        "the box sits between the number and the step"
    );
    text(&output, "2.");
}

#[test]
fn footnotes_and_tasks_share_body_typography_and_muted_rules() {
    for size in [FONT_SIZE, TRACE_BODY_FONT_SIZE] {
        let context = egui::Context::default();
        theme::apply(&context);
        let source = "# Heading\n\n- [ ] Pending task\n- [x] Completed task\n- Plain item\n\n> Quoted text.\n\nReference[^note].\n\n---\n\n[^note]: Footnote content.";
        let (output, _) = content_frame(&context, vec![], |ui, preview| {
            ui.style_mut().override_font_id = Some(egui::FontId::proportional(size));
            message(ui, source, preview);
        });
        for prefix in [
            "Heading",
            "Pending",
            "Completed",
            "Quoted",
            "Reference",
            "Footnote",
        ] {
            assert!(
                text(&output, prefix)
                    .galley
                    .job
                    .sections
                    .iter()
                    .all(|section| {
                        section.format.font_id.size == size
                            && section.format.background == egui::Color32::TRANSPARENT
                    }),
                "{prefix} must share body typography"
            );
        }
        assert_eq!(text(&output, "Reference").galley.job.text, "Reference[1].");
        assert_eq!(
            output
                .shapes
                .iter()
                .filter(|shape| matches!(&shape.shape,
                    egui::Shape::Text(text) if text.galley.job.text == "•"
                ))
                .count(),
            1,
            "task items must not get an extra bullet"
        );
        assert!(
            output.shapes.iter().all(|shape| !matches!(&shape.shape,
                egui::Shape::Text(text) if text.galley.job.text.contains(['☐', '☑'])
            )),
            "checkboxes must not depend on a font glyph"
        );
        assert!(
            output
                .shapes
                .iter()
                .filter(|shape| matches!(&shape.shape,
                    egui::Shape::LineSegment { stroke, .. } if stroke.color == CONTENT_LINE
                ))
                .count()
                >= 3
        );
    }
}

#[test]
fn nested_code_keeps_list_and_quote_layout_preview_and_reference_links() {
    let context = egui::Context::default();
    egui_extras::install_image_loaders(&context);
    theme::apply(&context);
    let source = "- List item\n\n  ```html\n  <h1>Nested preview</h1>\n  ```\n\n  Trailing paragraph with [reference][target].\n\n> ```rust\n> let quoted = 42;\n> ```\n\n[target]: https://example.com/reference";
    let (output, _) = frame(&context, source, vec![]);
    let item = text(&output, "List item");
    let code = text(&output, "<h1>Nested preview");
    let following = text(&output, "Trailing paragraph");
    assert!(code.pos.x >= item.pos.x, "list code must stay indented");
    assert_eq!(item.pos.x, following.pos.x);
    assert!(text(&output, "let quoted").pos.x > 16.);
    let (_, preview) = frame(&context, source, click(position(&output, "预览")));
    assert!(preview.unwrap().html.contains("Nested preview"));
    let (output, _) = frame(&context, source, vec![]);
    let reference = text(&output, "Trailing paragraph");
    let glyph = reference
        .galley
        .rows
        .iter()
        .flat_map(|row| &row.glyphs)
        .find(|glyph| {
            reference.galley.job.sections[glyph.section_index as usize]
                .format
                .color
                == context.style().visuals.hyperlink_color
        })
        .unwrap();
    let (clicked, _) = frame(
        &context,
        source,
        click(reference.pos + glyph.logical_rect().center().to_vec2()),
    );
    assert!(
        clicked
            .platform_output
            .commands
            .iter()
            .any(|command| matches!(command,
                egui::OutputCommand::OpenUrl(url) if url.url == "https://example.com/reference"
            ))
    );
}

#[test]
fn footnote_references_and_backlinks_scroll_inside_the_reply() {
    let context = egui::Context::default();
    theme::apply(&context);
    let source = format!(
        "Reference[^note].\n\n{}\n\n[^note]: Footnote destination.",
        "Long paragraph.\n\n".repeat(70)
    );
    let render = |events| {
        let mut offset = 0.;
        let (output, _) = content_frame(&context, events, |ui, preview| {
            offset = egui::ScrollArea::vertical()
                .animated(false)
                .show(ui, |ui| {
                    message(ui, &source, preview);
                })
                .state
                .offset
                .y;
        });
        (output, offset)
    };
    render(vec![]);
    let (output, offset) = render(vec![]);
    assert_eq!(offset, 0.);
    let reference = text(&output, "Reference");
    let glyph = reference.galley.rows[0]
        .glyphs
        .iter()
        .find(|glyph| glyph.chr == '1')
        .unwrap();
    render(click(
        reference.pos + glyph.logical_rect().center().to_vec2(),
    ));
    let (destination, offset) = render(vec![]);
    assert!(
        offset > 1000.,
        "footnote links must scroll to the definition"
    );
    let backlink = text(&destination, "[1]");
    let position = backlink.pos + backlink.galley.size() / 2.;
    let (clicked, _) = render(click(position));
    let (_, offset) = render(vec![]);
    assert!(
        offset < 1.,
        "footnote backlink must return to the reference"
    );
    assert!(
        clicked
            .platform_output
            .commands
            .iter()
            .all(|command| !matches!(command, egui::OutputCommand::OpenUrl(_)))
    );
}
