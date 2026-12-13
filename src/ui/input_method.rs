//! Keys that belong to an input method rather than to Janus.

use eframe::egui::{self, Event, ImeEvent, Key};

/// Takes out an Enter that picks or confirms what an input method is composing.
///
/// On Windows that key reaches egui as a plain Enter (the system reports it as
/// "processed by the input method", and egui falls back to the physical key), so
/// confirming Chinese or Japanese text would also send the message, add a line
/// or close a dialog. An Enter is the input method's while a composition shows
/// text, or when this frame's events commit or change one. `composing` carries
/// whether a composition was still showing at the end of the last frame.
pub(crate) fn hold_composing_enter(events: &mut Vec<Event>, composing: &mut bool) {
    if events
        .iter()
        .any(|event| matches!(event, Event::WindowFocused(false)))
    {
        *composing = false;
    }
    let composed = events.iter().any(|event| {
        matches!(
            event,
            Event::Ime(ImeEvent::Commit(_)) | Event::Ime(ImeEvent::Preedit(_))
        )
    });
    let mut showing = *composing;
    events.retain(|event| match event {
        Event::Ime(ImeEvent::Preedit(text)) => {
            showing = !text.is_empty();
            true
        }
        Event::Ime(ImeEvent::Commit(_) | ImeEvent::Disabled) => {
            showing = false;
            true
        }
        Event::Key {
            key: Key::Enter,
            pressed: true,
            ..
        } => !(showing || composed),
        _ => true,
    });
    *composing = showing;
}

/// [`hold_composing_enter`] for the window's input, with what is composing kept
/// from one frame to the next. Nothing composes without a focused field.
pub(crate) fn hold_window_composing_enter(context: &egui::Context, input: &mut egui::RawInput) {
    let id = egui::Id::new("input-method-composing");
    let focused = context.memory(|memory| memory.focused().is_some());
    let mut composing = focused && context.data(|data| data.get_temp(id).unwrap_or(false));
    hold_composing_enter(&mut input.events, &mut composing);
    context.data_mut(|data| data.insert_temp(id, composing));
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Modifiers;

    fn enter() -> Event {
        Event::Key {
            key: Key::Enter,
            physical_key: Some(Key::Enter),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    fn ime(event: ImeEvent) -> Event {
        Event::Ime(event)
    }

    fn enters(events: &[Event]) -> usize {
        events
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    Event::Key {
                        key: Key::Enter,
                        ..
                    }
                )
            })
            .count()
    }

    #[test]
    fn the_enter_that_confirms_a_composition_on_windows_is_left_to_the_input_method() {
        // Windows: the key comes first, then the input method ends and commits.
        let mut composing = false;
        let mut events = vec![
            enter(),
            ime(ImeEvent::Disabled),
            ime(ImeEvent::Commit("nihao".into())),
            ime(ImeEvent::Disabled),
        ];
        hold_composing_enter(&mut events, &mut composing);
        assert_eq!(enters(&events), 0);
        assert_eq!(events.len(), 3, "the commit still reaches the field");
        assert!(!composing);

        // The next Enter is the user's own and sends.
        let mut events = vec![enter()];
        hold_composing_enter(&mut events, &mut composing);
        assert_eq!(enters(&events), 1);
    }

    #[test]
    fn an_enter_while_a_composition_shows_waits_even_when_the_commit_comes_later() {
        let mut composing = false;
        let mut events = vec![ime(ImeEvent::Enabled), ime(ImeEvent::Preedit("ni".into()))];
        hold_composing_enter(&mut events, &mut composing);
        assert!(composing);

        let mut events = vec![enter()];
        hold_composing_enter(&mut events, &mut composing);
        assert_eq!(enters(&events), 0);
        assert!(composing);

        let mut events = vec![ime(ImeEvent::Commit("你".into()))];
        hold_composing_enter(&mut events, &mut composing);
        assert!(!composing);
    }

    #[test]
    fn enter_works_once_a_composition_is_cancelled_or_the_window_left() {
        for end in [
            ime(ImeEvent::Preedit(String::new())),
            ime(ImeEvent::Disabled),
            Event::WindowFocused(false),
        ] {
            let mut composing = false;
            hold_composing_enter(
                &mut vec![ime(ImeEvent::Preedit("ni".into()))],
                &mut composing,
            );
            hold_composing_enter(&mut vec![end.clone()], &mut composing);
            let mut events = vec![enter()];
            hold_composing_enter(&mut events, &mut composing);
            assert_eq!(enters(&events), 1, "{end:?}");
        }
    }

    #[test]
    fn an_input_method_that_is_only_switched_on_leaves_enter_alone() {
        // macOS reports the input method as enabled as soon as a field has focus.
        let mut composing = false;
        let mut events = vec![ime(ImeEvent::Enabled), enter()];
        hold_composing_enter(&mut events, &mut composing);
        assert_eq!(enters(&events), 1);
        assert!(!composing);
    }

    #[test]
    fn the_window_keeps_a_composition_only_while_a_field_has_focus() {
        let context = egui::Context::default();
        let frame = |events: Vec<Event>| {
            let mut input = egui::RawInput {
                events,
                ..Default::default()
            };
            hold_window_composing_enter(&context, &mut input);
            enters(&input.events)
        };
        let field = egui::Id::new("field");
        context.memory_mut(|memory| memory.request_focus(field));
        frame(vec![ime(ImeEvent::Preedit("ni".into()))]);
        assert_eq!(frame(vec![enter()]), 0);

        context.memory_mut(|memory| memory.surrender_focus(field));
        assert_eq!(frame(vec![enter()]), 1);
    }
}
