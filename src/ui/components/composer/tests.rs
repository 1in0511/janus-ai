use super::*;
use crate::domain::{Settings, settings::SendShortcut};

fn frame(
    context: &egui::Context,
    settings: &Settings,
    text: &mut String,
    focus: &mut bool,
    events: Vec<egui::Event>,
) -> (Action, f32, egui::FullOutput) {
    frame_with_usage(context, settings, text, focus, events, None)
}

fn frame_with_usage(
    context: &egui::Context,
    settings: &Settings,
    text: &mut String,
    focus: &mut bool,
    events: Vec<egui::Event>,
    usage: Option<(u64, crate::domain::context::UsageSource)>,
) -> (Action, f32, egui::FullOutput) {
    let mut result = (Action::default(), 0.);
    let output = context.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900., 650.),
            )),
            events,
            ..Default::default()
        },
        |context| {
            egui::CentralPanel::default().show(context, |ui| {
                ui.add_space(320.);
                let top = ui.cursor().min.y;
                result.0 = show(
                    ui,
                    Composer {
                        chat: 1,
                        text,
                        attachments: &[],
                        attaching: false,
                        workspace: None,
                        instructions: "",
                        busy: false,
                        focus,
                        can_focus: true,
                        models: model_picker::ModelList {
                            selected: "fixture",
                            models: &[],
                            loading: false,
                            error: None,
                        },
                        force_model_menu: false,
                        settings,
                        usage,
                    },
                );
                result.1 = ui.cursor().min.y - top;
            });
        },
    );
    (result.0, result.1, output)
}

fn enter(modifiers: Modifiers) -> Vec<egui::Event> {
    vec![egui::Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }]
}

#[test]
fn send_shortcuts_preserve_newlines_and_input_height_is_bounded() {
    for shortcut in [SendShortcut::Enter, SendShortcut::CommandEnter] {
        let context = egui::Context::default();
        theme::apply(&context);
        egui_extras::install_image_loaders(&context);
        let mut settings = Settings::default();
        settings.preferences.send_shortcut = shortcut;
        settings.preferences.input_max_height = 100.;
        let mut text = String::new();
        let mut focus = true;
        frame(&context, &settings, &mut text, &mut focus, vec![]);
        frame(&context, &settings, &mut text, &mut focus, vec![]);
        assert!(
            !frame(
                &context,
                &settings,
                &mut text,
                &mut focus,
                enter(Modifiers::SHIFT)
            )
            .0
            .send
        );
        assert_eq!(text, "\n");
        if shortcut == SendShortcut::CommandEnter {
            assert!(
                !frame(
                    &context,
                    &settings,
                    &mut text,
                    &mut focus,
                    enter(Modifiers::NONE)
                )
                .0
                .send
            );
            assert_eq!(text, "\n\n");
        }
        let modifier = if shortcut == SendShortcut::Enter {
            Modifiers::NONE
        } else {
            Modifiers::COMMAND
        };
        assert!(
            frame(&context, &settings, &mut text, &mut focus, enter(modifier))
                .0
                .send
        );
        text = "line\n".repeat(200);
        let height = frame(&context, &settings, &mut text, &mut focus, vec![]).1;
        assert!(
            height < 200.,
            "input grew beyond configured viewport: {height}"
        );
    }
}

#[test]
fn the_context_meter_shows_the_latest_call_against_the_window() {
    assert_eq!(compact_tokens(850), "850");
    assert_eq!(compact_tokens(12_345), "12.3K");
    assert_eq!(compact_tokens(200_000), "200K");
    assert_eq!(compact_tokens(1_000_000), "1M");
    let context = egui::Context::default();
    theme::apply(&context);
    let settings = Settings {
        connection: crate::domain::settings::ModelService {
            context_window_tokens: 200_000,
            ..Default::default()
        },
        ..Default::default()
    };
    let texts = |output: &egui::FullOutput| -> Vec<String> {
        output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect()
    };
    let (mut text, mut focus) = (String::new(), false);
    let usage = Some((12_345, crate::domain::context::UsageSource::Reported));
    let (_, _, output) =
        frame_with_usage(&context, &settings, &mut text, &mut focus, vec![], usage);
    assert!(
        texts(&output).iter().any(|t| t == "12.3K / 200K"),
        "{:?}",
        texts(&output)
    );
    let (_, _, output) = frame(&context, &settings, &mut text, &mut focus, vec![]);
    assert!(!texts(&output).iter().any(|t| t.contains(" / ")));
}
