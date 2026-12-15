//! Keys that belong to an input method rather than to Janus.

use eframe::egui::{self, Event, ImeEvent};

/// Takes out the key presses an input method used for what it is composing.
///
/// On Windows such a key reaches egui as if it were typed (the system reports it
/// as "processed by the input method", and egui falls back to the physical key),
/// so Enter confirming Chinese or Japanese text would also send the message, Esc
/// cancelling it would stop the reply or close a dialog, and Backspace would
/// take a character out of the field as well. A key is the input method's while
/// a composition shows text, or when what comes right after it in the frame is
/// the input method committing or closing its composition. Such a key coming
/// back up is the input method's too: a V let go while typing 拼音 would
/// otherwise look like the paste shortcut, which reaches egui only as V coming up.
pub(crate) fn hold_input_method_keys(events: &mut Vec<Event>, held: &mut Held) {
    // Whether the next key or input method event after each one ends a composition,
    // and whether it starts or shows one. On X11 a composition starts with what egui
    // reports as `Disabled`, followed by `Enabled` and the text: that `Disabled` ends
    // nothing.
    let mut ends_next = false;
    let mut starts_next = false;
    let mut ended = vec![false; events.len()];
    for (at, event) in events.iter().enumerate().rev() {
        match event {
            Event::Ime(ImeEvent::Commit(_)) => (ends_next, starts_next) = (true, false),
            Event::Ime(ImeEvent::Disabled) => ends_next = !starts_next,
            Event::Ime(ImeEvent::Enabled) => (ends_next, starts_next) = (false, true),
            Event::Ime(ImeEvent::Preedit(text)) => {
                (ends_next, starts_next) = (false, !text.is_empty());
            }
            Event::Text(_) => (ends_next, starts_next) = (false, false),
            Event::Key { pressed: true, .. } => {
                ended[at] = ends_next;
                (ends_next, starts_next) = (false, false);
            }
            _ => {}
        }
    }
    let mut showing = held.composing;
    let mut at = 0;
    events.retain(|event| {
        let used = ended[at];
        at += 1;
        match event {
            Event::Ime(ImeEvent::Preedit(text)) => {
                showing = !text.is_empty();
                true
            }
            Event::Ime(ImeEvent::Commit(_) | ImeEvent::Disabled) => {
                showing = false;
                true
            }
            // Keys let go outside the window never come up here.
            Event::WindowFocused(false) => {
                showing = false;
                held.keys.clear();
                true
            }
            Event::Key {
                key, pressed: true, ..
            } => {
                let kept = !(showing || used);
                if kept {
                    // One that came up unseen must not take this key's release.
                    held.keys.clear();
                } else if !held.keys.contains(key) {
                    held.keys.push(*key);
                }
                kept
            }
            Event::Key {
                key,
                pressed: false,
                ..
            } => match held.keys.iter().position(|held| held == key) {
                Some(at) => {
                    held.keys.swap_remove(at);
                    false
                }
                None => true,
            },
            _ => true,
        }
    });
    held.composing = showing;
}

/// What [`hold_input_method_keys`] carries from one frame to the next.
#[derive(Clone, Debug, Default)]
pub(crate) struct Held {
    /// Whether a composition was still showing at the end of the last frame.
    composing: bool,
    /// Keys pressed for the input method that have not come up yet.
    keys: Vec<egui::Key>,
}

/// [`hold_input_method_keys`] for the window's input, with what is composing
/// kept from one frame to the next. Nothing composes without a focused field.
pub(crate) fn hold_window_input_method_keys(context: &egui::Context, input: &mut egui::RawInput) {
    let id = egui::Id::new("input-method-held");
    let focused = context.memory(|memory| memory.focused().is_some());
    let mut held: Held = context.data(|data| data.get_temp(id).unwrap_or_default());
    held.composing &= focused;
    hold_input_method_keys(&mut input.events, &mut held);
    context.data_mut(|data| data.insert_temp(id, held));
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Key, Modifiers};

    fn press(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    fn release(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    fn ime(event: ImeEvent) -> Event {
        Event::Ime(event)
    }

    fn presses(events: &[Event]) -> Vec<Key> {
        events
            .iter()
            .filter_map(|event| match event {
                Event::Key {
                    key, pressed: true, ..
                } => Some(*key),
                _ => None,
            })
            .collect()
    }

    fn frame(events: Vec<Event>, composing: &mut Held) -> Vec<Event> {
        let mut events = events;
        hold_input_method_keys(&mut events, composing);
        events
    }

    #[test]
    fn the_enter_that_confirms_a_composition_on_windows_is_left_to_the_input_method() {
        // Windows: the key comes first, then the input method ends and commits.
        let mut composing = Held::default();
        let events = frame(
            vec![
                press(Key::Enter),
                ime(ImeEvent::Disabled),
                ime(ImeEvent::Commit("nihao".into())),
                ime(ImeEvent::Disabled),
                release(Key::Enter),
            ],
            &mut composing,
        );
        assert!(presses(&events).is_empty());
        assert_eq!(events.len(), 3, "the commit still reaches the field");
        assert!(!composing.composing);

        // The next Enter is the user's own and sends.
        let events = frame(vec![press(Key::Enter)], &mut composing);
        assert_eq!(presses(&events), [Key::Enter]);
    }

    #[test]
    fn esc_and_backspace_that_change_a_composition_on_windows_stay_with_it() {
        let mut composing = Held::default();
        // Cancelling: the input method closes its composition with no commit.
        let events = frame(
            vec![
                press(Key::Escape),
                ime(ImeEvent::Disabled),
                ime(ImeEvent::Disabled),
            ],
            &mut composing,
        );
        assert!(presses(&events).is_empty());
        // Deleting a letter from it, when the input method gives no cursor.
        let events = frame(
            vec![press(Key::Backspace), ime(ImeEvent::Disabled)],
            &mut composing,
        );
        assert!(presses(&events).is_empty());
    }

    #[test]
    fn a_key_typed_before_a_composition_starts_in_the_same_frame_is_kept() {
        let mut composing = Held::default();
        // Windows: Enter sends, then the first letter of the next words.
        let events = frame(
            vec![
                press(Key::Enter),
                press(Key::N),
                ime(ImeEvent::Enabled),
                ime(ImeEvent::Disabled),
            ],
            &mut composing,
        );
        assert_eq!(presses(&events), [Key::Enter, Key::N]);
        // macOS: the letter goes to the input method alone.
        let events = frame(
            vec![
                press(Key::Enter),
                ime(ImeEvent::Preedit("n".into())),
                ime(ImeEvent::Commit("n".into())),
            ],
            &mut composing,
        );
        assert_eq!(presses(&events), [Key::Enter]);
        // Korean: the syllable is committed, then Enter arrives as itself.
        let events = frame(
            vec![
                ime(ImeEvent::Preedit("한".into())),
                ime(ImeEvent::Disabled),
                ime(ImeEvent::Commit("한".into())),
                press(Key::Enter),
            ],
            &mut composing,
        );
        assert_eq!(presses(&events), [Key::Enter]);
        // X11: a composition starts with an empty preedit, which egui reports as
        // `Disabled`, then `Enabled` and the text.
        for start in [
            vec![
                ime(ImeEvent::Disabled),
                ime(ImeEvent::Enabled),
                ime(ImeEvent::Preedit("n".into())),
            ],
            vec![ime(ImeEvent::Disabled), ime(ImeEvent::Preedit("n".into()))],
        ] {
            let mut composing = Held::default();
            let mut events = vec![press(Key::Enter)];
            events.extend(start);
            let events = frame(events, &mut composing);
            assert_eq!(presses(&events), [Key::Enter]);
            assert!(composing.composing);
        }
        // A commit followed at once by the next composition still ends the first.
        let mut composing = Held::default();
        let events = frame(
            vec![
                press(Key::Enter),
                ime(ImeEvent::Commit("你".into())),
                ime(ImeEvent::Disabled),
                ime(ImeEvent::Enabled),
                ime(ImeEvent::Preedit("h".into())),
            ],
            &mut composing,
        );
        assert!(presses(&events).is_empty());
    }

    #[test]
    fn a_key_while_a_composition_shows_waits_even_when_the_commit_comes_later() {
        let mut composing = Held::default();
        frame(
            vec![ime(ImeEvent::Enabled), ime(ImeEvent::Preedit("ni".into()))],
            &mut composing,
        );
        assert!(composing.composing);

        let events = frame(vec![press(Key::Enter), press(Key::Escape)], &mut composing);
        assert!(presses(&events).is_empty());
        assert!(composing.composing);

        frame(vec![ime(ImeEvent::Commit("你".into()))], &mut composing);
        assert!(!composing.composing);
    }

    #[test]
    fn keys_work_once_a_composition_is_cancelled_or_the_window_left() {
        for end in [
            ime(ImeEvent::Preedit(String::new())),
            ime(ImeEvent::Disabled),
            Event::WindowFocused(false),
        ] {
            let mut composing = Held::default();
            frame(vec![ime(ImeEvent::Preedit("ni".into()))], &mut composing);
            frame(vec![end.clone()], &mut composing);
            let events = frame(vec![press(Key::Enter)], &mut composing);
            assert_eq!(presses(&events), [Key::Enter], "{end:?}");
        }
        // A key pressed while the composition showed, before the window was left in
        // the same frame, is still the input method's.
        let mut composing = Held::default();
        frame(vec![ime(ImeEvent::Preedit("ni".into()))], &mut composing);
        let events = frame(
            vec![
                press(Key::Enter),
                Event::WindowFocused(false),
                press(Key::Escape),
            ],
            &mut composing,
        );
        assert_eq!(presses(&events), [Key::Escape]);
        assert!(!composing.composing);
    }

    #[test]
    fn a_key_the_input_method_took_comes_up_there_too() {
        let keys = |events: &[Event]| -> Vec<(Key, bool)> {
            events
                .iter()
                .filter_map(|event| match event {
                    Event::Key { key, pressed, .. } => Some((*key, *pressed)),
                    _ => None,
                })
                .collect()
        };
        // Windows, Microsoft Pinyin: "lv" for 绿.
        let mut composing = Held::default();
        frame(
            vec![press(Key::L), ime(ImeEvent::Preedit("l".into()))],
            &mut composing,
        );
        let events = frame(
            vec![
                release(Key::L),
                press(Key::V),
                ime(ImeEvent::Preedit("lü".into())),
            ],
            &mut composing,
        );
        assert_eq!(keys(&events), [(Key::L, false)]);
        // Let go a frame later, V is not the paste shortcut coming up.
        let events = frame(vec![release(Key::V)], &mut composing);
        assert!(keys(&events).is_empty());
        frame(vec![ime(ImeEvent::Commit("绿".into()))], &mut composing);

        // Typed afterwards, or as the shortcut that only comes up, V is the user's.
        let events = frame(vec![press(Key::V), release(Key::V)], &mut composing);
        assert_eq!(keys(&events), [(Key::V, true), (Key::V, false)]);
        let events = frame(vec![release(Key::V)], &mut composing);
        assert_eq!(keys(&events), [(Key::V, false)]);

        // A key the input method took and that came up outside the window, or
        // unseen, holds no later release back.
        for between in [vec![Event::WindowFocused(false)], vec![press(Key::A)]] {
            frame(vec![ime(ImeEvent::Preedit("n".into()))], &mut composing);
            frame(vec![press(Key::V)], &mut composing);
            frame(vec![ime(ImeEvent::Commit("n".into()))], &mut composing);
            frame(between, &mut composing);
            let events = frame(vec![release(Key::V)], &mut composing);
            assert_eq!(keys(&events), [(Key::V, false)]);
        }
    }

    #[test]
    fn an_input_method_that_is_only_switched_on_leaves_keys_alone() {
        // macOS reports the input method as enabled as soon as a field has focus.
        let mut composing = Held::default();
        let events = frame(
            vec![ime(ImeEvent::Enabled), press(Key::Enter)],
            &mut composing,
        );
        assert_eq!(presses(&events), [Key::Enter]);
        assert!(!composing.composing);
    }

    #[test]
    fn the_window_keeps_a_composition_only_while_a_field_has_focus() {
        let context = egui::Context::default();
        let frame = |events: Vec<Event>| {
            let mut input = egui::RawInput {
                events,
                ..Default::default()
            };
            hold_window_input_method_keys(&context, &mut input);
            presses(&input.events).len()
        };
        let field = egui::Id::new("field");
        context.memory_mut(|memory| memory.request_focus(field));
        frame(vec![ime(ImeEvent::Preedit("ni".into()))]);
        assert_eq!(frame(vec![press(Key::Enter)]), 0);

        context.memory_mut(|memory| memory.surrender_focus(field));
        assert_eq!(frame(vec![press(Key::Enter)]), 1);
    }
}
