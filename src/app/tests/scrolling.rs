use super::*;
use crate::ui::layout::scroll::{self, Region};

fn frame(app: &mut JanusApp, context: &egui::Context) -> (egui::FullOutput, Region) {
    let output = chat_frame(app, context, vec![]);
    let region = scroll::take_regions(context).pop().unwrap();
    (output, region)
}

#[test]
fn a_new_instruction_immediately_scrolls_to_the_bottom_after_reading_earlier_messages() {
    for follow_output in [false, true] {
        let mut app = app();
        app.state.settings.preferences.follow_output = follow_output;
        app.state.chats[0].draft.clear();
        app.state.chats[0].begin("Original instruction".into());
        app.state.chats[0].append_answer(&"Earlier conversation content.\n\n".repeat(80));
        let (cancel, _cancelled) = oneshot::channel();
        app.active.insert(1, Active::reply(7, cancel));
        let context = egui::Context::default();
        theme::apply(&context);
        theme::apply_preferences(&context, app.state.settings.preferences);
        scroll::enable_native(&context, true);
        let (_, initial) = frame(&mut app, &context);
        assert!(initial.offset > 1000.);
        scroll::request_offset(&context, initial.id, 100.);
        assert_eq!(frame(&mut app, &context).1.offset, 100.);
        app.state.chats[0].append_answer("More output from the same request.\n\n");
        assert_eq!(frame(&mut app, &context).1.offset, 100.);

        app.stop(1);
        app.state.chats[0].begin("LATEST_INSTRUCTION".into());
        let (cancel, _cancelled) = oneshot::channel();
        app.active.insert(1, Active::reply(8, cancel));
        // A native offset already queued before submission must not undo the jump.
        scroll::request_offset(&context, initial.id, 50.);
        let (output, latest) = frame(&mut app, &context);
        assert_eq!(latest.offset, latest.content_height - latest.rect.height());
        assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
            egui::Shape::Text(text) if text.galley.job.text == "LATEST_INSTRUCTION"
                && shape.clip_rect.intersects(egui::Rect::from_min_size(text.pos, text.galley.size()))
        )), "the submitted instruction is visible in the first displayed frame");

        app.state.chats[0].append_answer(&"New answer content.\n\n".repeat(30));
        let (_, streaming) = frame(&mut app, &context);
        if follow_output {
            assert_eq!(
                streaming.offset,
                streaming.content_height - streaming.rect.height()
            );
        } else {
            assert_eq!(streaming.offset, latest.offset);
            assert!(streaming.content_height - streaming.rect.height() > streaming.offset + 100.);
        }
        app.stop(1);
    }
}

#[test]
fn a_finished_last_reply_far_out_of_view_is_not_laid_out_on_every_frame() {
    let mut app = app();
    app.state.chats[0].draft.clear();
    for turn in 0..8 {
        app.state.chats[0].begin(format!("Question {turn}"));
        app.state.chats[0].append_answer(&format!("Answer {turn}.\n\n").repeat(30));
    }
    app.state.chats[0].begin("Last question".into());
    app.state.chats[0].append_answer("LAST_REPLY_MARKER");
    let context = egui::Context::default();
    context.enable_accesskit();
    theme::apply(&context);
    theme::apply_preferences(&context, app.state.settings.preferences);
    scroll::enable_native(&context, true);
    let laid_out = |output: &egui::FullOutput| {
        output
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .any(|(_, node)| {
                [node.label(), node.value()]
                    .into_iter()
                    .flatten()
                    .any(|text| text.contains("LAST_REPLY_MARKER"))
            })
    };
    let (output, region) = frame(&mut app, &context);
    assert!(laid_out(&output), "the newest reply is drawn at the bottom");
    scroll::request_offset(&context, region.id, 0.);
    frame(&mut app, &context);
    let (output, region) = frame(&mut app, &context);
    assert_eq!(region.offset, 0.);
    assert!(
        !laid_out(&output),
        "a finished newest reply far above the view keeps its measured room instead"
    );
}

#[test]
fn a_reply_out_of_view_is_measured_again_once_zoomed() {
    let mut app = app();
    app.state.chats[0].draft.clear();
    for turn in 0..8 {
        app.state.chats[0].begin(format!("Question {turn}"));
        app.state.chats[0]
            .append_answer(&format!("Answer {turn} wraps over a few lines. ").repeat(60));
    }
    app.state.chats[0].begin("Last question".into());
    app.state.chats[0].append_answer("LAST_REPLY_MARKER");
    let context = egui::Context::default();
    context.enable_accesskit();
    theme::apply(&context);
    theme::apply_preferences(&context, app.state.settings.preferences);
    scroll::enable_native(&context, true);
    // A window wide enough that the chat keeps its widest column at either zoom, as it
    // does on most screens: only the scale tells the text wraps differently.
    let size = egui::vec2(2400., 900.);
    let frame = |app: &mut JanusApp| {
        let output = chat_frame_at_size(app, &context, vec![], size);
        let region = scroll::take_regions(&context).pop().unwrap();
        let laid_out = output
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .any(|(_, node)| {
                [node.label(), node.value()]
                    .into_iter()
                    .flatten()
                    .any(|text| text.contains("LAST_REPLY_MARKER"))
            });
        (laid_out, region)
    };
    let (_, region) = frame(&mut app);
    scroll::request_offset(&context, region.id, 0.);
    frame(&mut app);
    assert!(
        !frame(&mut app).0,
        "far above the view, the reply keeps its room"
    );
    context.set_zoom_factor(1.2);
    assert!(frame(&mut app).0, "measured again once zoomed");
}
