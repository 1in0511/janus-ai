use super::*;

fn key(key: egui::Key, modifiers: Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn flatten<'a>(shapes: impl Iterator<Item = &'a egui::Shape>, into: &mut Vec<&'a egui::Shape>) {
    for shape in shapes {
        match shape {
            egui::Shape::Vec(inner) => flatten(inner.iter(), into),
            shape => into.push(shape),
        }
    }
}

fn text_at(output: &egui::FullOutput, wanted: &str) -> Option<egui::Pos2> {
    output
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.job.text == wanted => Some(text.pos),
            _ => None,
        })
}

#[test]
fn find_steps_through_matching_messages_marks_them_and_closes_with_escape() {
    let mut app = app();
    let chat = &mut app.state.chats[0];
    for turn in 0..60 {
        let (question, answer) = match turn {
            2 => (
                "Where is the old NEEDLE report?".to_owned(),
                format!("Answer {turn}"),
            ),
            59 => (
                format!("Question {turn}"),
                "The needle report is in docs.".to_owned(),
            ),
            _ => (format!("Question {turn}"), format!("Answer {turn}")),
        };
        chat.messages.push(Message::text(Role::User, &question));
        chat.messages.push(Message::text(Role::Assistant, &answer));
    }
    let context = egui::Context::default();
    theme::apply(&context);
    let frame = |app: &mut JanusApp, events: Vec<egui::Event>| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                events,
                time: Some(context.input(|input| input.time) + 1. / 60.),
                ..Default::default()
            },
            |context| app.draw(context),
        )
    };
    frame(&mut app, vec![]);
    frame(&mut app, vec![key(egui::Key::F, Modifiers::COMMAND)]);
    assert!(app.find.is_some(), "Cmd+F opens the find bar");
    frame(&mut app, vec![]);
    frame(&mut app, vec![egui::Event::Text("needle".into())]);
    let mut output = frame(&mut app, vec![]);
    for _ in 0..30 {
        output = frame(&mut app, vec![]);
    }
    assert_eq!(
        app.state.chats[0].draft, "保留的对话草稿",
        "typing went to the find bar"
    );
    // The newest match comes first, marked where the word is.
    assert!(text_at(&output, "2/2").is_some());
    let newest = text_at(&output, "The needle report is in docs.").expect("newest match shown");
    let mut shapes = Vec::new();
    flatten(
        output.shapes.iter().map(|clipped| &clipped.shape),
        &mut shapes,
    );
    let color = theme::palette(&context).find_match();
    let marks: Vec<_> = shapes
        .iter()
        .filter_map(|shape| match shape {
            egui::Shape::Rect(rect) if rect.fill == color => Some(rect.rect),
            _ => None,
        })
        .collect();
    assert!(
        marks
            .iter()
            .any(|mark| (mark.center().y - newest.y).abs() < 20. && mark.left() >= newest.x - 2.),
        "the word is marked: {marks:?} near {newest:?}"
    );
    // Enter goes to the earlier match, which sits on a page of history not yet shown.
    frame(&mut app, vec![key(egui::Key::Enter, Modifiers::NONE)]);
    for _ in 0..30 {
        output = frame(&mut app, vec![]);
    }
    assert!(text_at(&output, "1/2").is_some());
    let older = text_at(&output, "Where is the old NEEDLE report?").expect("older match shown");
    assert!((0.0..650.).contains(&older.y), "scrolled to it: {older:?}");
    // Shift+Enter wraps back to the newest.
    frame(&mut app, vec![key(egui::Key::Enter, Modifiers::SHIFT)]);
    for _ in 0..30 {
        output = frame(&mut app, vec![]);
    }
    assert!(text_at(&output, "2/2").is_some());
    // Escape closes the bar and the marks go with it.
    frame(&mut app, vec![key(egui::Key::Escape, Modifiers::NONE)]);
    assert!(app.find.is_none());
    let output = frame(&mut app, vec![]);
    let mut shapes = Vec::new();
    flatten(
        output.shapes.iter().map(|clipped| &clipped.shape),
        &mut shapes,
    );
    assert!(
        !shapes
            .iter()
            .any(|shape| matches!(shape, egui::Shape::Rect(rect) if rect.fill == color))
    );
}

#[test]
fn find_does_not_open_over_the_welcome_page_of_an_empty_chat() {
    let mut app = app();
    assert!(app.state.chats[0].messages.is_empty());
    app.open_find();
    assert!(app.find.is_none());
}

#[test]
fn opening_a_chat_from_the_search_finds_the_text_in_it() {
    let mut app = app();
    let mut other = Chat::new(2);
    other.title = "Release plan".into();
    other
        .messages
        .push(Message::text(Role::User, "Where is the NEEDLE?"));
    other
        .messages
        .push(Message::text(Role::Assistant, "In the haystack."));
    app.state.chats.push(other);
    app.search = "needle".into();
    let context = egui::Context::default();
    theme::apply(&context);
    let frame = |app: &mut JanusApp, events: Vec<egui::Event>| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                events,
                time: Some(context.input(|input| input.time) + 1. / 60.),
                ..Default::default()
            },
            |context| app.draw(context),
        )
    };
    frame(&mut app, vec![]);
    let row = text_at(&frame(&mut app, vec![]), "Release plan").expect("the match is listed");
    let at = row + egui::vec2(10., 8.);
    frame(
        &mut app,
        vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    assert_eq!(app.state.selected, Some(2));
    let mut output = frame(&mut app, vec![]);
    for _ in 0..5 {
        output = frame(&mut app, vec![]);
    }
    assert!(app.find.as_ref().is_some_and(|find| find.chat == 2));
    assert!(text_at(&output, "1/1").is_some());
}

#[test]
fn a_find_bar_left_on_another_chat_does_not_take_escape_or_mark_settings() {
    let mut app = app();
    app.state.chats[0]
        .messages
        .push(Message::text(Role::User, "Where is the needle?"));
    let context = egui::Context::default();
    theme::apply(&context);
    let frame = |app: &mut JanusApp, events: Vec<egui::Event>| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                events,
                time: Some(context.input(|input| input.time) + 1. / 60.),
                ..Default::default()
            },
            |context| app.draw(context),
        )
    };
    let marked = |context: &egui::Context| {
        context.data(|data| {
            data.get_temp::<std::sync::Arc<str>>(egui::Id::new("find-in-chat-needle"))
                .is_some()
        })
    };
    app.find = Some(crate::ui::pages::conversation::Find::searching(
        app.state.chats[0].id,
        "needle",
    ));
    frame(&mut app, vec![]);
    frame(&mut app, vec![]);
    assert!(marked(&context), "the word is marked in the chat");
    // Settings mark nothing, and the bar is back with the chat.
    app.open_settings();
    frame(&mut app, vec![]);
    assert!(!marked(&context));
    assert!(app.find.is_some());
    app.close_preferences();
    frame(&mut app, vec![]);
    assert!(marked(&context));
    // A new chat has no bar for Escape to close.
    frame(&mut app, vec![key(egui::Key::N, Modifiers::COMMAND)]);
    assert_ne!(app.state.selected, Some(app.state.chats[0].id));
    assert!(app.find.is_none());
    assert!(!marked(&context));
}
