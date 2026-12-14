use super::*;

fn streamed_frame(
    context: &egui::Context,
    source: &str,
    events: Vec<egui::Event>,
) -> (egui::FullOutput, Option<PreviewRequest>) {
    content_frame(context, events, |ui, preview| {
        let _ = streaming_message(ui, source, true, preview);
    })
}

#[test]
fn a_new_code_fence_keeps_existing_prose_stable_and_preserves_inline_html_preview_and_copy() {
    let context = egui::Context::default();
    let prose = "Existing ⚠\u{fe0f} **formatted** answer.";
    for _ in 0..40 {
        streamed_frame(&context, prose, vec![]);
    }
    let (before, _) = streamed_frame(&context, prose, vec![]);
    let source = format!("{prose}\n\n```html\n<h1>Hello</h1>\n```");
    let (after, _) = streamed_frame(&context, &source, vec![]);
    let paragraph = |output: &egui::FullOutput| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text.starts_with("Existing") => {
                    Some(text.galley.clone())
                }
                _ => None,
            })
            .unwrap()
    };
    assert_eq!(
        paragraph(&before).rows[0].visuals.mesh,
        paragraph(&after).rows[0].visuals.mesh
    );
    let (copied, _) = streamed_frame(&context, &source, click(position(&after, "复制代码")));
    assert!(copied.platform_output.commands.iter().any(|command| matches!(command, egui::OutputCommand::CopyText(text) if text == "<h1>Hello</h1>\n")));
    let (_, preview) = streamed_frame(&context, &source, click(position(&after, "预览")));
    let preview = preview.unwrap();
    assert!(preview.html.contains("<h1>Hello</h1>"));
    assert!(preview.region.is_some());
}

#[test]
fn a_long_code_block_streams_in_highlighted_parts_and_finishes_highlighted_whole() {
    // Blank lines every ten lines let the streamed block be cut into parts.
    let code: String = (0..300)
        .map(|i| {
            if i % 10 == 9 {
                "\n".to_owned()
            } else {
                format!("let value{i}: u32 = compute({i}); // note\n")
            }
        })
        .collect();
    let source = format!("Here is the file:\n\n```rust\n{code}```\n");
    let job = |output: &egui::FullOutput| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == code => {
                    Some(text.galley.job.clone())
                }
                _ => None,
            })
            .expect("the code block is drawn")
    };
    let context = egui::Context::default();
    streamed_frame(&context, &source, vec![]);
    let (output, _) = streamed_frame(&context, &source, vec![]);
    let streamed = job(&output);
    // The parts join back into the code, every byte coloured once.
    let mut covered = 0;
    for section in &streamed.sections {
        assert_eq!(section.byte_range.start, covered);
        covered = section.byte_range.end;
    }
    assert_eq!(covered, code.len());
    let (output, _) = frame(&context, &source, vec![]);
    let finished = job(&output);
    let whole = egui_extras::syntax_highlighting::highlight(
        &context,
        &context.style(),
        &egui_extras::syntax_highlighting::CodeTheme::from_style(&context.style()),
        &code,
        "rs",
    );
    assert_eq!(finished.sections.len(), whole.sections.len());
}

#[test]
fn text_already_shown_stays_shown_when_what_holds_it_changes() {
    let frame = |context: &egui::Context, source: &str, time: f64| {
        context.run(
            egui::RawInput {
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600., 650.),
                )),
                ..Default::default()
            },
            |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    let _ = streaming_message(ui, source, true, &mut None);
                });
            },
        )
    };
    let opacity = |output: &egui::FullOutput, label: &str| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == label => {
                    Some(text.opacity_factor)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {label}"))
    };
    // A tight list that becomes loose, and a list that grows a loose item.
    for (settled, next, shown) in [
        ("1. first", "1. first\n\n2. second", "first"),
        ("- alpha\n- beta", "- alpha\n- beta\n\n- gamma", "alpha"),
    ] {
        let context = egui::Context::default();
        let mut time = 1.;
        for _ in 0..4 {
            frame(&context, settled, time);
            time += 0.5;
        }
        assert_eq!(opacity(&frame(&context, settled, time), shown), 1.);
        let after = frame(&context, next, time + 0.016);
        assert_eq!(opacity(&after, shown), 1., "{settled:?} → {next:?}");
    }
}

#[test]
fn a_list_marker_still_on_its_own_does_not_turn_the_line_above_into_a_heading() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    let fonts = |output: &egui::FullOutput, label: &str| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == label => Some(
                    text.galley
                        .job
                        .sections
                        .iter()
                        .map(|section| (section.format.font_id.clone(), section.format.color))
                        .collect::<Vec<_>>(),
                ),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {label}"))
    };
    let (settled, _) = streamed_frame(&context, "Steps:", vec![]);
    for next in ["Steps:\n-", "Steps:\n- ", "Steps:\n=="] {
        let (output, _) = streamed_frame(&context, next, vec![]);
        assert_eq!(
            fonts(&output, "Steps:"),
            fonts(&settled, "Steps:"),
            "{next:?}"
        );
    }
    // Once a reply has settled, it is read as written.
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    frame(&context, "Title\n==", vec![]);
    let (heading, _) = frame(&context, "Title\n==", vec![]);
    let (plain, _) = frame(&context, "Title", vec![]);
    assert_ne!(fonts(&heading, "Title"), fonts(&plain, "Title"));
}

#[test]
fn bold_and_code_still_streaming_in_show_without_their_marks() {
    let shown = |source: &str, streaming: bool| {
        let context = egui::Context::default();
        crate::ui::theme::apply(&context);
        let render = |context: &egui::Context| match streaming {
            true => streamed_frame(context, source, vec![]).0,
            false => frame(context, source, vec![]).0,
        };
        render(&context);
        render(&context)
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.job.text.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("|")
    };
    assert_eq!(shown("Say **Import", true), "Say Import");
    assert_eq!(shown("Run `cargo", true), "Run cargo");
    assert_eq!(shown("**Run `cargo", true), "Run cargo");
    // Nothing to close: a code block still being written, or a mark with nothing after it.
    assert!(shown("```\nlet **x", true).contains("let **x"));
    assert!(shown("Say **", true).contains("**"));
    // A reply that has finished shows what it says.
    assert_eq!(shown("Say **Import", false), "Say **Import");
}
