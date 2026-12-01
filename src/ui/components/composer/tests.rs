use super::*;
use crate::domain::{Settings, settings::SendShortcut};

fn frame(
    context: &egui::Context,
    settings: &Settings,
    text: &mut String,
    focus: &mut bool,
    events: Vec<egui::Event>,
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
