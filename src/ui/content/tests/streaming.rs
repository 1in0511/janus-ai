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
