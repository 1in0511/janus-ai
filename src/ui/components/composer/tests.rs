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
    frame_in(context, settings, text, focus, events, usage, None)
}

/// A frame of the field in a chat whose workspace holds `files`, when there are some.
fn frame_in(
    context: &egui::Context,
    settings: &Settings,
    text: &mut String,
    focus: &mut bool,
    events: Vec<egui::Event>,
    usage: Option<(u64, crate::domain::context::UsageSource)>,
    files: Option<&[String]>,
) -> (Action, f32, egui::FullOutput) {
    let mut result = (Action::default(), 0.);
    let usage = usage.map(|(tokens, source)| {
        crate::domain::context::ContextUsage::new(settings, tokens, source)
    });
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
                        attaching: None,
                        web_search: None,
                        read_only: None,
                        workspace: files.map(|_| std::path::Path::new("/workspace")),
                        instructions: "",
                        prompts: &settings.prompts,
                        command: None,
                        files: files.unwrap_or_default(),
                        busy: false,
                        queued: false,
                        recent_workspaces: &[],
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
                        context: usage.as_ref().map(|usage| {
                            crate::ui::components::context_panel::Context {
                                usage,
                                window: settings.context_window(),
                                steps: &[],
                                last_cost: None,
                                spend: None,
                                sent: false,
                            }
                        }),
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

#[test]
fn slash_lists_matching_prompts_names_starting_with_it_first() {
    use crate::domain::settings::SavedPrompt;
    let prompt = |name: &str| SavedPrompt {
        name: name.into(),
        prompt: "text".into(),
    };
    let prompts = [
        prompt("Rewrite tone"),
        prompt("Translate"),
        prompt("  "),
        prompt(" trim "),
        prompt("Summary"),
    ];
    assert_eq!(prompt_matches(&prompts, "t"), [1, 3, 0]);
    assert_eq!(prompt_matches(&prompts, "TR"), [1, 3]);
    assert_eq!(prompt_matches(&prompts, ""), [0, 1, 3, 4]);
    assert!(prompt_matches(&prompts, "x").is_empty());
}

#[test]
fn enter_or_tab_takes_the_highlighted_prompt_instead_of_sending() {
    use crate::domain::settings::SavedPrompt;
    let context = egui::Context::default();
    let settings = Settings {
        prompts: vec![
            SavedPrompt {
                name: "translate".into(),
                prompt: "Translate: {{input}}".into(),
            },
            SavedPrompt {
                name: "tighten".into(),
                prompt: "Make it shorter:".into(),
            },
        ],
        ..Default::default()
    };
    let mut text = "/t".to_owned();
    let mut focus = true;
    frame(&context, &settings, &mut text, &mut focus, vec![]);
    let (_, _, output) = frame(&context, &settings, &mut text, &mut focus, vec![]);
    let shown: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.job.text.clone()),
            _ => None,
        })
        .collect();
    assert!(
        shown.iter().any(|text| text.starts_with("/translate")),
        "{shown:?}"
    );
    let (action, ..) = frame(
        &context,
        &settings,
        &mut text,
        &mut focus,
        enter(Modifiers::NONE),
    );
    assert_eq!(action.pick_prompt, Some(0));
    assert!(!action.send);
    let down = vec![egui::Event::Key {
        key: Key::ArrowDown,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }];
    frame(&context, &settings, &mut text, &mut focus, down);
    let tab = vec![egui::Event::Key {
        key: Key::Tab,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }];
    let (action, ..) = frame(&context, &settings, &mut text, &mut focus, tab);
    assert_eq!(action.pick_prompt, Some(1));
    assert_eq!(text, "/t", "the field is left to the caller");
    // Past the name, Enter sends as usual. (Tab also moved the focus on; the app puts
    // it back after a pick.)
    text = "/t is a letter".into();
    focus = true;
    frame(&context, &settings, &mut text, &mut focus, vec![]);
    let (action, ..) = frame(
        &context,
        &settings,
        &mut text,
        &mut focus,
        enter(Modifiers::NONE),
    );
    assert_eq!(action.pick_prompt, None);
    assert!(action.send);
}

fn texts(output: &egui::FullOutput) -> Vec<String> {
    output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.job.text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn at_lists_workspace_files_and_enter_writes_the_path() {
    let context = egui::Context::default();
    let settings = Settings::default();
    let files: Vec<String> = [
        "README.md",
        "src/main.rs",
        "src/ui/view.rs",
        "docs/preview.md",
    ]
    .map(str::to_owned)
    .to_vec();
    let mut focus = true;
    let mut text = "look at @vie".to_owned();
    let mut run = |text: &mut String, events| {
        frame_in(
            &context,
            &settings,
            text,
            &mut focus,
            events,
            None,
            Some(&files),
        )
    };
    run(&mut text, vec![]);
    let (action, _, output) = run(&mut text, vec![]);
    assert!(action.wants_files);
    let shown = texts(&output);
    let first = shown
        .iter()
        .position(|t| t.starts_with("@view.rs"))
        .unwrap();
    let second = shown
        .iter()
        .position(|t| t.starts_with("@preview.md"))
        .unwrap();
    assert!(
        first < second,
        "names starting with it come first: {shown:?}"
    );
    let (action, ..) = run(&mut text, enter(Modifiers::NONE));
    assert!(!action.send);
    assert!(action.draft_changed);
    assert_eq!(text, "look at @src/ui/view.rs ");
    // After the space, or inside a word, `@` lists nothing and Enter sends.
    let (action, _, output) = run(&mut text, vec![]);
    assert!(!action.wants_files);
    assert!(!texts(&output).iter().any(|t| t.starts_with("@view.rs")));
    let mut mail = "write to me@vie".to_owned();
    run(&mut mail, vec![]);
    let (action, ..) = run(&mut mail, enter(Modifiers::NONE));
    assert!(action.send && !action.wants_files);
}

#[test]
fn at_lists_nothing_without_a_workspace() {
    let context = egui::Context::default();
    let settings = Settings::default();
    let mut focus = true;
    let mut text = "@main".to_owned();
    frame(&context, &settings, &mut text, &mut focus, vec![]);
    let (action, ..) = frame(&context, &settings, &mut text, &mut focus, vec![]);
    assert!(!action.wants_files);
}

fn key(key: Key, modifiers: Modifiers) -> Vec<egui::Event> {
    vec![egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }]
}

#[test]
fn the_at_list_keeps_its_choice_takes_clicks_and_leaves_shift_alone() {
    let context = egui::Context::default();
    let settings = Settings::default();
    let files: Vec<String> = ["a/view1.rs", "b/view22.rs", "c/view333.rs"]
        .map(str::to_owned)
        .to_vec();
    let mut focus = true;
    let mut run = |text: &mut String, events| {
        frame_in(
            &context,
            &settings,
            text,
            &mut focus,
            events,
            None,
            Some(&files),
        )
    };
    // Down in one frame, Enter in a later one.
    // (Two frames first: the field holds on to the arrow keys from its second frame.)
    let mut text = "@view".to_owned();
    run(&mut text, vec![]);
    run(&mut text, vec![]);
    run(&mut text, key(Key::ArrowDown, Modifiers::NONE));
    run(&mut text, vec![]);
    let (action, ..) = run(&mut text, key(Key::Enter, Modifiers::NONE));
    assert_eq!(text, "@b/view22.rs ");
    assert!(action.picked_file, "the app gives the field its focus back");
    // Shift+Enter is a new line, not a pick.
    let mut text = "see @view".to_owned();
    run(&mut text, vec![]);
    run(&mut text, key(Key::Enter, Modifiers::SHIFT));
    assert!(text.starts_with("see @view"), "{text:?}");
    assert!(!text.contains(".rs"), "{text:?}");
    // A click on a row picks it, though the press takes the focus from the field.
    let mut text = "请看@view3".to_owned();
    run(&mut text, vec![]);
    let (action, _, output) = run(&mut text, vec![]);
    assert!(action.wants_files, "@ after Chinese text lists files");
    let row = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text.starts_with("@view333.rs") => {
                Some(text.pos + egui::vec2(6., 4.))
            }
            _ => None,
        })
        .expect("the row is shown");
    let press = |pressed| egui::Event::PointerButton {
        pos: row,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    run(&mut text, vec![egui::Event::PointerMoved(row), press(true)]);
    run(&mut text, vec![press(false)]);
    assert_eq!(text, "请看@c/view333.rs ");
}

#[test]
fn a_draft_with_pictures_is_noted_only_for_a_model_known_not_to_take_them() {
    use crate::domain::{
        attachment::Attachment,
        model::{ContextSource, ModelContext},
    };
    let file = |name: &str, media_type: &str| Attachment {
        name: name.into(),
        media_type: media_type.into(),
        ..Default::default()
    };
    let (picture, text) = (
        file("photo.png", "image/png"),
        file("notes.txt", "text/plain"),
    );
    let mut settings = Settings {
        connection: crate::domain::settings::ModelService {
            model: "text-only".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    // Models no catalog knows are not noted: the service says so if it refuses.
    assert_eq!(
        picture_note(&settings, std::slice::from_ref(&picture)),
        None
    );
    for (images, noted) in [(Some(false), true), (Some(true), false), (None, false)] {
        let mut context = ModelContext::new(128000, None, ContextSource::ModelsDev).unwrap();
        context.images = images;
        settings.model_contexts.insert("text-only".into(), context);
        let note = picture_note(&settings, &[text.clone(), picture.clone()]);
        assert_eq!(note.is_some(), noted, "{images:?}");
        if let Some(note) = note {
            assert!(note.contains("text-only 不接受图片输入"), "{note}");
        }
        assert_eq!(picture_note(&settings, std::slice::from_ref(&text)), None);
    }
}

#[test]
fn a_workspace_chat_notes_a_model_its_service_says_calls_no_tools() {
    use crate::domain::model::{ContextSource, ModelContext};
    let mut settings = Settings {
        connection: crate::domain::settings::ModelService {
            model: "gemma3:4b".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let workspace = Some(Path::new("/tmp/project"));
    assert_eq!(super::tools_note(&settings, workspace), None);
    for (tools, noted) in [(Some(false), true), (Some(true), false), (None, false)] {
        let mut context = ModelContext::new(32768, None, ContextSource::Service).unwrap();
        context.tools = tools;
        settings.model_contexts.insert("gemma3:4b".into(), context);
        let note = super::tools_note(&settings, workspace);
        assert_eq!(note.is_some(), noted, "{tools:?}");
        if let Some(note) = note {
            assert!(note.contains("gemma3:4b 不能调用工具"), "{note}");
        }
        // A chat without a workspace goes on without tools.
        assert_eq!(super::tools_note(&settings, None), None);
    }
}

#[test]
fn a_resting_pointer_leaves_the_arrow_keys_their_choice_and_typing_starts_over() {
    let context = egui::Context::default();
    let settings = Settings::default();
    let files: Vec<String> = ["a/view1.rs", "b/view22.rs", "c/view333.rs"]
        .map(str::to_owned)
        .to_vec();
    let mut focus = true;
    let mut run = |text: &mut String, events| {
        frame_in(
            &context,
            &settings,
            text,
            &mut focus,
            events,
            None,
            Some(&files),
        )
    };
    let mut text = "@view".to_owned();
    run(&mut text, vec![]);
    let (_, _, output) = run(&mut text, vec![]);
    let row = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text.starts_with("@view333.rs") => {
                Some(text.pos + egui::vec2(6., 4.))
            }
            _ => None,
        })
        .expect("the row is shown");
    // The pointer moves onto the last row, which takes the choice, and rests there.
    run(
        &mut text,
        vec![egui::Event::PointerMoved(egui::pos2(5., 5.))],
    );
    run(&mut text, vec![egui::Event::PointerMoved(row)]);
    run(&mut text, vec![]);
    run(&mut text, key(Key::ArrowDown, Modifiers::NONE));
    run(&mut text, vec![]);
    let (action, ..) = run(&mut text, key(Key::Enter, Modifiers::NONE));
    assert_eq!(
        text, "@a/view1.rs ",
        "Down from the last row wraps to the first"
    );
    assert!(action.picked_file);
    // Typing more starts the choice over at the best match.
    let mut text = "@view".to_owned();
    run(&mut text, vec![egui::Event::PointerGone]);
    run(&mut text, vec![]);
    run(&mut text, key(Key::ArrowDown, Modifiers::NONE));
    run(&mut text, key(Key::ArrowDown, Modifiers::NONE));
    run(&mut text, key(Key::Backspace, Modifiers::NONE));
    assert_eq!(text, "@vie");
    run(&mut text, vec![]);
    run(&mut text, key(Key::Enter, Modifiers::NONE));
    assert_eq!(text, "@a/view1.rs ");
}

#[test]
fn a_picture_that_comes_with_pasted_text_is_not_attached() {
    let context = egui::Context::default();
    let settings = Settings::default();
    let mut focus = true;
    let mut run = |text: &mut String, events| {
        frame_in(&context, &settings, text, &mut focus, events, None, None)
    };
    let v = |pressed, modifiers| egui::Event::Key {
        key: Key::V,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    };
    let release = || v(false, Modifiers::COMMAND);
    let mut text = String::new();
    run(&mut text, vec![]);
    run(&mut text, vec![]);
    run(&mut text, vec![egui::Event::Paste("A1\tB1".into())]);
    let (action, ..) = run(&mut text, vec![release()]);
    assert_eq!(text, "A1\tB1");
    assert!(!action.paste_image, "cells copied from a spreadsheet");
    let (action, ..) = run(&mut text, vec![release()]);
    assert!(action.paste_image, "a picture alone is attached");
    // Command let go before V.
    let (action, ..) = run(&mut text, vec![v(false, Modifiers::NONE)]);
    assert!(
        action.paste_image,
        "a picture pasted with Command let go first"
    );
    // A V typed as a letter is no paste.
    let typed = vec![v(true, Modifiers::NONE), egui::Event::Text("v".into())];
    let (action, ..) = run(&mut text, typed);
    assert!(!action.paste_image);
    let (action, ..) = run(&mut text, vec![v(false, Modifiers::NONE)]);
    assert!(!action.paste_image, "a typed v");
    assert!(text.ends_with('v'), "{text}");
}

#[test]
fn files_copied_in_a_file_manager_are_pasted_as_files_not_their_names() {
    let context = egui::Context::default();
    let settings = Settings::default();
    let mut focus = true;
    let mut run = |text: &mut String, events| {
        frame_in(&context, &settings, text, &mut focus, events, None, None)
    };
    let release = egui::Event::Key {
        key: Key::V,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    };
    let mut text = "see ".to_owned();
    run(&mut text, vec![]);
    run(&mut text, vec![]);
    let copied = vec![std::path::PathBuf::from("/reports/q3.pdf")];
    crate::platform::copied::copy(copied.clone());
    // Finder puts the file's name on the clipboard as text beside the file.
    let (action, ..) = run(&mut text, vec![egui::Event::Paste("q3.pdf".into())]);
    assert_eq!(action.paste_files, copied);
    assert_eq!(text, "see ");
    // Nor is the picture of its icon, also on the clipboard, attached.
    let (action, ..) = run(&mut text, vec![release]);
    assert!(!action.paste_image);
    // Text copied afterwards goes into the field again.
    crate::platform::copied::copy(Vec::new());
    let (action, ..) = run(&mut text, vec![egui::Event::Paste("q3.pdf".into())]);
    assert!(action.paste_files.is_empty());
    assert_eq!(text, "see q3.pdf");
}

#[test]
fn long_pasted_text_goes_as_a_file_and_short_text_into_the_field() {
    let context = egui::Context::default();
    let settings = Settings::default();
    let mut focus = true;
    let mut run = |text: &mut String, events| {
        frame_in(&context, &settings, text, &mut focus, events, None, None)
    };
    let mut text = "see:".to_owned();
    run(&mut text, vec![]);
    run(&mut text, vec![]);
    let log: String = (1..=600).map(|line| format!("line {line}\n")).collect();
    let (action, ..) = run(&mut text, vec![egui::Event::Paste(log.clone())]);
    assert_eq!(action.paste_text.as_deref(), Some(log.as_str()));
    assert_eq!(text, "see:");
    let one_line = "x".repeat(20_001);
    let (action, ..) = run(&mut text, vec![egui::Event::Paste(one_line.clone())]);
    assert_eq!(action.paste_text, Some(one_line));
    let (action, ..) = run(&mut text, vec![egui::Event::Paste(" a short note".into())]);
    assert_eq!(action.paste_text, None);
    assert_eq!(text, "see: a short note");
}
