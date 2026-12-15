use super::*;

fn text(output: &egui::FullOutput) -> String {
    output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.job.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}
fn settle(context: &egui::Context, source: &str) -> egui::FullOutput {
    for _ in 0..30 {
        frame(context, source, vec![]);
    }
    frame(context, source, vec![]).0
}

#[test]
fn html_details_toggle_markdown_body_and_collapse_without_reserved_space() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    let source = "Before\n\n<details>\n<summary>Click to expand</summary>\n\nHidden **bold** body.\n\n- A task\n</details>\n\nAfter";
    let closed = settle(&context, source);
    assert!(!text(&closed).contains("Hidden"));
    assert!(text(&closed).contains("Click to expand"));
    assert!(!text(&closed).contains("<details>"));
    let closed_y = position(&closed, "After").y;
    frame(
        &context,
        source,
        click(position(&closed, "Click to expand")),
    );
    let open = settle(&context, source);
    assert!(text(&open).contains("Hidden bold body."), "{}", text(&open));
    assert!(position(&open, "After").y > closed_y + 30.);
    frame(&context, source, click(position(&open, "Click to expand")));
    let closed_again = settle(&context, source);
    assert!(!text(&closed_again).contains("Hidden"));
    assert!((position(&closed_again, "After").y - closed_y).abs() < 1.);
}

#[test]
fn a_closed_section_opens_while_the_find_bar_looks_for_its_text() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    let source = "<details>\n<summary>Steps</summary>\n\nRun the needle test.\n</details>\n\nAfter";
    assert!(!text(&settle(&context, source)).contains("needle"));
    crate::ui::content::find::set(&context, Some("NEEDLE"));
    let found = settle(&context, source);
    assert!(
        text(&found).contains("Run the needle test."),
        "{}",
        text(&found)
    );
    // Closed by hand, it stays closed for that search, and opens for the next.
    frame(&context, source, click(position(&found, "Steps")));
    assert!(!text(&settle(&context, source)).contains("needle"));
    crate::ui::content::find::set(&context, Some("test"));
    assert!(text(&settle(&context, source)).contains("needle"));
    // Once the search ends, it is as it was.
    crate::ui::content::find::set(&context, None);
    assert!(!text(&settle(&context, source)).contains("needle"));
    crate::ui::content::find::set(&context, Some("other"));
    assert!(!text(&settle(&context, source)).contains("needle"));
}

#[test]
fn nested_open_panels_code_examples_and_stream_growth_keep_their_state() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    egui_extras::install_image_loaders(&context);
    let source = "<details open>\n<summary>Outer</summary>\n\nVisible\n\n<details>\n<summary>Inner</summary>\n\nNested body\n</details>\n\n```html\n<details>literal</details>\n```\n</details>\n\n`<details>inline</details>`";
    let output = settle(&context, source);
    assert!(text(&output).contains("Visible"), "{}", text(&output));
    assert!(!text(&output).contains("Nested body"));
    assert!(text(&output).contains("<details>literal</details>"));
    assert!(text(&output).contains("<details>inline</details>"));
    frame(&context, source, click(position(&output, "Inner")));
    let growing = format!("{source}\n\nFollowing streamed text");
    assert!(text(&settle(&context, &growing)).contains("Nested body"));
    for length in 1..source.len() {
        if source.is_char_boundary(length) {
            frame(&context, &source[..length], vec![]);
        }
    }
}

#[test]
fn details_named_in_a_sentence_fold_nothing_away() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    let source = "HTML5 has <details> and <summary> tags for this.\n\nMore text after.\n\n## Next section\n\n- <details>\n  <summary>In a list</summary>\n\n  Folded\n  </details>";
    let output = settle(&context, source);
    let shown = text(&output);
    assert!(shown.contains("More text after."), "{shown}");
    assert!(shown.contains("Next section"), "{shown}");
    assert!(shown.contains(" and "), "{shown}");
    // A panel that starts its line, in a list here, still folds.
    assert!(shown.contains("In a list"), "{shown}");
    assert!(!shown.contains("Folded"), "{shown}");
}
