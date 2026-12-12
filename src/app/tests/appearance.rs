use super::*;
use crate::domain::settings::Appearance;

fn luminance(color: egui::Color32) -> f32 {
    let color = egui::Rgba::from(color);
    0.2126 * color.r() + 0.7152 * color.g() + 0.0722 * color.b()
}

fn contrast(a: egui::Color32, b: egui::Color32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn shapes(shapes: &[egui::epaint::ClippedShape]) -> Vec<egui::Shape> {
    fn flatten(shape: &egui::Shape, into: &mut Vec<egui::Shape>) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| flatten(shape, into)),
            shape => into.push(shape.clone()),
        }
    }
    let mut all = Vec::new();
    for shape in shapes {
        flatten(&shape.shape, &mut all);
    }
    all
}

fn frame(app: &mut JanusApp, context: &egui::Context) -> egui::FullOutput {
    context.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1100., 800.),
            )),
            time: Some(context.input(|input| input.time) + 1. / 60.),
            ..Default::default()
        },
        |context| app.draw(context),
    )
}

/// Every surface stays dark and every piece of text stays readable on it.
fn assert_dark(output: &egui::FullOutput, page: &str) {
    let colors = theme::palette::Palette::of(egui::Theme::Dark);
    let mut texts = 0;
    for shape in shapes(&output.shapes) {
        match shape {
            // Surfaces, not glyph-sized marks, which invert like text does.
            egui::Shape::Rect(rect)
                if rect.fill.a() == 255 && rect.rect.width().min(rect.rect.height()) > 24. =>
            {
                assert!(
                    luminance(rect.fill) < 0.05 || rect.fill == colors.accent,
                    "{page}: a light surface {:?} at {:?}",
                    rect.fill,
                    rect.rect
                );
            }
            egui::Shape::Text(text) => {
                for section in &text.galley.job.sections {
                    let color = text.override_text_color.unwrap_or(
                        if section.format.color == egui::Color32::PLACEHOLDER {
                            text.fallback_color
                        } else {
                            section.format.color
                        },
                    );
                    let content = &text.galley.job.text[section.byte_range.clone()];
                    if content.trim().is_empty() || color.a() < 255 || color == colors.on_accent() {
                        continue;
                    }
                    texts += 1;
                    assert!(
                        contrast(color, colors.main) >= 3.,
                        "{page}: {content:?} in {color:?} is hard to read on the dark background"
                    );
                }
            }
            _ => {}
        }
    }
    assert!(texts > 5, "{page}: drew too little text to check");
}

#[test]
fn the_dark_appearance_keeps_surfaces_dark_and_text_readable() {
    let mut app = app();
    let chat = &mut app.state.chats[0];
    chat.messages
        .push(Message::text(Role::User, "Show me a table and some code"));
    chat.messages.push(Message::text(
        Role::Assistant,
        "## Result\n\n| Name | Value |\n|---|---|\n| a | 1 |\n\n```rust\nfn main() {\n    println!(\"hi\");\n}\n```\n\n> A quote with `inline code` and a [link](https://example.com).\n\n- [x] done\n- [ ] open",
    ));
    app.state.settings.preferences.appearance = Appearance::Dark;
    app.settings_draft.preferences.appearance = Appearance::Dark;
    let context = egui::Context::default();
    egui_extras::install_image_loaders(&context);
    #[cfg(target_os = "macos")]
    crate::platform::macos::apply_system_fonts(&context).unwrap();
    theme::apply(&context);
    let mut output = frame(&mut app, &context);
    for _ in 0..2 {
        output = frame(&mut app, &context);
    }
    assert_eq!(context.theme(), egui::Theme::Dark);
    assert!(context.style().visuals.dark_mode);
    assert_dark(&output, "chat");

    app.open_settings();
    for _ in 0..3 {
        output = frame(&mut app, &context);
    }
    assert_dark(&output, "settings");

    // Light again, and the system's choice when it has one.
    app.state.settings.preferences.appearance = Appearance::Light;
    app.settings_draft.preferences.appearance = Appearance::Light;
    frame(&mut app, &context);
    assert_eq!(context.theme(), egui::Theme::Light);
    assert_eq!(theme::palette(&context).main, theme::MAIN_FILL);
    app.settings_draft.preferences.appearance = Appearance::System;
    frame(&mut app, &context);
    assert_eq!(context.theme(), egui::Theme::Light, "no system answer here");
}

#[test]
fn dark_status_colors_stay_legible() {
    let colors = theme::palette::Palette::of(egui::Theme::Dark);
    for surface in [colors.main, colors.sidebar, colors.input] {
        assert!(contrast(colors.text, surface) >= 7., "{surface:?}");
        assert!(contrast(colors.muted, surface) >= 4.5, "{surface:?}");
    }
    for color in [
        colors.error_text(),
        colors.success_text(),
        colors.diff_added_text(),
        colors.diff_removed_text(),
    ] {
        assert!(contrast(color, colors.main) >= 4.5, "{color:?}");
    }
    assert!(contrast(colors.on_accent(), colors.accent) >= 4.5);
    // Hover and press tints only lift the surface a little, as they darken it in light.
    for (tint, most) in [(colors.hover, 12), (colors.pressed, 20)] {
        let [r, _, _, a] = tint.to_array();
        let blended = f32::from(r) + f32::from(colors.main.r()) * (1. - f32::from(a) / 255.);
        let lift = blended - f32::from(colors.main.r());
        assert!(lift > 3. && lift <= most as f32, "{tint:?} lifts by {lift}");
    }
}

/// A window left alone stops drawing: nothing asks for frames it does not need, which
/// would keep the CPU awake and drain a laptop's battery.
#[test]
fn an_idle_window_asks_for_no_more_frames() {
    for case in ["welcome", "settings", "chat"] {
        let mut app = app();
        match case {
            "welcome" => {
                app.state.settings.base_url.clear();
                app.settings_draft = app.state.settings.clone();
            }
            "settings" => app.page = crate::ui::pages::Page::Settings,
            _ => {
                app.state.chats[0].begin("hello".into());
                app.state.chats[0]
                    .append_answer("A reply with **bold** text.\n\n```rust\nfn main() {}\n```");
            }
        }
        let context = egui::Context::default();
        theme::apply(&context);
        // Animations and the debounced save settle within a few seconds.
        for _ in 0..300 {
            frame(&mut app, &context);
        }
        let output = frame(&mut app, &context);
        assert_eq!(
            output.viewport_output[&egui::ViewportId::ROOT].repaint_delay,
            std::time::Duration::MAX,
            "{case}"
        );
    }
}
