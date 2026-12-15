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

#[test]
fn a_message_sent_with_the_find_bar_on_a_match_is_followed_again() {
    let mut app = app();
    app.state.settings.preferences.follow_output = true;
    app.state.chats[0].draft.clear();
    app.state.chats[0].begin("Original instruction".into());
    app.state.chats[0].append_answer(&"Earlier conversation content.\n\n".repeat(80));
    let context = egui::Context::default();
    theme::apply(&context);
    theme::apply_preferences(&context, app.state.settings.preferences);
    scroll::enable_native(&context, true);
    app.find = Some(crate::ui::pages::conversation::Find::searching(
        1, "Original",
    ));
    for _ in 0..5 {
        frame(&mut app, &context);
    }
    let (_, found) = frame(&mut app, &context);
    let bottom = |region: &Region| region.content_height - region.rect.height();
    assert!(found.offset + 100. < bottom(&found), "the match is shown");
    // Output of the request it is on stays where the reader is.
    let (cancel, _cancelled) = oneshot::channel();
    app.active.insert(1, Active::reply(7, cancel));
    frame(&mut app, &context);
    app.stop(1);
    // A message sent is followed, though the bar still has its match.
    app.state.chats[0].begin("LATEST_INSTRUCTION".into());
    let (cancel, _cancelled) = oneshot::channel();
    app.active.insert(1, Active::reply(8, cancel));
    frame(&mut app, &context);
    app.state.chats[0].append_answer(&"New answer content.\n\n".repeat(30));
    let (_, streaming) = frame(&mut app, &context);
    assert_eq!(streaming.offset, bottom(&streaming));
    assert!(app.find.is_some());
    app.stop(1);
}

#[test]
fn a_chat_opens_on_its_newest_message_when_output_is_not_followed() {
    let mut app = app();
    app.state.settings.preferences.follow_output = false;
    app.state.chats[0].draft.clear();
    for turn in 0..30 {
        app.state.chats[0].begin(format!("Question {turn}"));
        app.state.chats[0].append_answer(&format!("Answer {turn}.\n\n").repeat(6));
    }
    let context = egui::Context::default();
    theme::apply(&context);
    theme::apply_preferences(&context, app.state.settings.preferences);
    scroll::enable_native(&context, true);
    frame(&mut app, &context);
    let (_, opened) = frame(&mut app, &context);
    assert_eq!(opened.offset, opened.content_height - opened.rect.height());
    // Where the reader scrolls to stays.
    scroll::request_offset(&context, opened.id, 100.);
    frame(&mut app, &context);
    assert_eq!(frame(&mut app, &context).1.offset, 100.);
}

#[test]
fn earlier_messages_load_above_the_one_being_read() {
    let mut app = app();
    app.state.chats[0].draft.clear();
    for turn in 0..30 {
        app.state.chats[0].begin(format!("Question {turn}"));
        app.state.chats[0].append_answer(&format!("Answer {turn}.\n\n").repeat(3));
    }
    let context = egui::Context::default();
    theme::apply(&context);
    theme::apply_preferences(&context, app.state.settings.preferences);
    scroll::enable_native(&context, true);
    for _ in 0..3 {
        frame(&mut app, &context);
    }
    let (_, opened) = frame(&mut app, &context);
    scroll::request_offset(&context, opened.id, 0.);
    frame(&mut app, &context);
    let shown = |output: &egui::FullOutput, label: &str| {
        output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text)
                if text.galley.job.text == label
                    && text.pos.x > 200.
                    && shape
                        .clip_rect
                        .intersects(egui::Rect::from_min_size(text.pos, text.galley.size())) =>
            {
                Some(text.pos)
            }
            _ => None,
        })
    };
    let (output, _) = frame(&mut app, &context);
    let read = shown(&output, "Question 10").expect("the first message shown");
    let button = shown(&output, "加载较早的消息（还有 20 条）").expect("earlier ones offered");
    let at = button + egui::vec2(8., 6.);
    let press = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    chat_frame(
        &mut app,
        &context,
        vec![egui::Event::PointerMoved(at), press(true), press(false)],
    );
    scroll::take_regions(&context);
    let mut output = frame(&mut app, &context).0;
    for _ in 0..30 {
        output = frame(&mut app, &context).0;
    }
    let after = shown(&output, "Question 10").expect("still in view");
    assert!(after.y <= read.y + 1., "{after:?} against {read:?}");
    // The message loaded right above it is above the view.
    assert!(shown(&output, "Answer 9.").is_none());
}
