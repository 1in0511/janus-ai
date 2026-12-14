use super::*;
use crate::ui::theme::{FONT_SIZE, TABLE_HEADER_FILL, TABLE_LINE};

fn text<'a>(output: &'a egui::FullOutput, prefix: &str) -> &'a egui::epaint::TextShape {
    output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text.starts_with(prefix) => Some(text),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing table cell: {prefix}"))
}

#[test]
fn tables_share_prose_typography_wrap_cells_and_keep_rows_separate() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    #[cfg(target_os = "macos")]
    crate::platform::macos::apply_system_fonts(&context).unwrap();
    let source = format!(
        "| Original | Meaning |\n|---|---|\n| Verify your account {} | **创建账号**，设置 `login` 信息。 |\n| Email | 邮箱 |\n\nFollowing paragraph.",
        "with your payment provider ".repeat(12)
    );
    let (output, _) = frame(&context, &source, vec![]);
    let header = text(&output, "Original");
    let body = text(&output, "Verify your account");
    let next = text(&output, "Email");
    assert!(body.galley.rows.len() > 1, "long cells must wrap");
    assert!(next.pos.y > body.pos.y + body.galley.size().y);
    for prefix in [
        "Original",
        "Meaning",
        "Verify",
        "创建账号",
        "Email",
        "Following",
    ] {
        let cell = text(&output, prefix);
        assert!(cell.galley.job.sections.iter().all(|section| {
            section.format.font_id.size == FONT_SIZE
                && section.format.background == egui::Color32::TRANSPARENT
        }));
    }
    let header_rect = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Rect(rect) if rect.fill == TABLE_HEADER_FILL => Some(rect.rect),
            _ => None,
        })
        .unwrap();
    assert!(header.pos.x - header_rect.left() >= 11.);
    assert!(header.pos.y - header_rect.top() >= 8.);
    assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
        egui::Shape::LineSegment { stroke, .. } if stroke.color == TABLE_LINE
    )));
}

#[test]
fn centered_and_right_aligned_table_links_remain_clickable_after_wrapping() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    let source = "| Left | Center | Right |\n|:---|:---:|---:|\n| Plain | [Center link that wraps over several lines in the cell, as one far too long for the room the table has in a reply](https://example.com/center) | [Right link](https://example.com/right) |";
    for (prefix, url, align) in [
        (
            "Center link",
            "https://example.com/center",
            egui::Align::Center,
        ),
        ("Right link", "https://example.com/right", egui::Align::Max),
    ] {
        let (output, _) = frame(&context, source, vec![]);
        let cell = text(&output, prefix);
        assert_eq!(cell.galley.job.halign, align);
        if align == egui::Align::Center {
            assert!(cell.galley.rows.len() > 1);
        }
        let glyph = cell.galley.rows.last().unwrap().glyphs.last().unwrap();
        let position = cell.pos + glyph.logical_rect().center().to_vec2();
        let (clicked, _) = frame(&context, source, click(position));
        assert!(
            clicked
                .platform_output
                .commands
                .iter()
                .any(|command| matches!(command,
                    egui::OutputCommand::OpenUrl(open) if open.url == url
                )),
            "{prefix} must open its destination"
        );
    }
}

#[test]
fn appending_streamed_table_rows_does_not_restart_existing_cells() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    let source = "| Original | Meaning |\n|---|---|\n| First row | Existing text |";
    let render = |source: &str, time: f64| {
        context.run(
            egui::RawInput {
                time: Some(time),
                ..Default::default()
            },
            |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    streaming_message(ui, source, true, &mut None);
                });
            },
        )
    };
    render(source, 1.);
    let before = render(source, 2.);
    let after = render(&format!("{source}\n| New row | New text |"), 2.1);
    assert_eq!(text(&before, "Original").pos, text(&after, "Original").pos);
    for prefix in ["Original", "Meaning", "First row", "Existing text"] {
        assert_eq!(
            text(&before, prefix).galley.rows[0].visuals.mesh,
            text(&after, prefix).galley.rows[0].visuals.mesh,
            "appending a row must preserve {prefix}"
        );
    }
    assert_eq!(text(&after, "New row").opacity_factor, 0.);
}

#[test]
fn line_breaks_comments_and_formatting_tags_in_cells_read_as_text() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    let source = "| Step | Notes |\n|---|---|\n| One | first<br>second<!-- hidden --> |\n| Two | x<sup>2</sup> and <kbd>Ctrl</kbd> with <custom> |\n";
    frame(&context, source, vec![]);
    let (output, _) = frame(&context, source, vec![]);
    let notes = text(&output, "first");
    assert_eq!(notes.galley.job.text, "first\nsecond");
    assert!(notes.galley.rows.len() >= 2);
    let job = &text(&output, "x2").galley.job;
    assert_eq!(job.text, "x2 and Ctrl with <custom>");
    let size = |at: usize| {
        let section = job
            .sections
            .iter()
            .find(|section| section.byte_range.contains(&at))
            .unwrap();
        (section.format.font_id.size, section.format.valign)
    };
    assert!(size(1).0 < size(0).0 * 0.8, "the superscript is smaller");
    assert_eq!(size(1).1, egui::Align::TOP);
    assert_eq!(size(3).0, size(0).0);
}

#[test]
fn columns_are_as_wide_as_their_text_and_long_text_takes_the_rest() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    let long = "A description long enough that it has to wrap over several lines in its column. "
        .repeat(3);
    let source = format!("| # | Description |\n|---|---|\n| 1 | {long} |");
    let (output, _) = frame(&context, &source, vec![]);
    let number = text(&output, "1");
    let description = text(&output, "A description");
    // The number's column holds the number, and the description takes the rest.
    assert!(
        description.pos.x - number.pos.x < 80.,
        "{:?}",
        description.pos
    );
    assert!(
        description.galley.size().x > 600.,
        "{:?}",
        description.galley.size()
    );
    assert!(description.galley.rows.len() > 1);
    // A table whose text fits is only as wide as its text.
    let (output, _) = frame(&context, "| a | b |\n|---|---|\n| 1 | 2 |", vec![]);
    let header = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Rect(rect) if rect.fill == TABLE_HEADER_FILL => Some(rect.rect),
            _ => None,
        })
        .unwrap();
    assert!(header.width() < 200., "{header:?}");
}
