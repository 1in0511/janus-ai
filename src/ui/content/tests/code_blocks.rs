use super::*;

#[test]
fn long_paths_keep_controls_visible_and_code_blocks_compact() {
    let context = egui::Context::default();
    let path = format!("{}page.html", "nested/".repeat(40));
    let payload = serde_json::json!({
        "path": path,
        "html": "<h1>Hello</h1>",
        "javascript": "document.title = 'ready';"
    })
    .to_string();
    let mut render = |ui: &mut egui::Ui, preview: &mut Option<PreviewRequest>| {
        parameters(ui, &payload, None, preview);
    };
    content_frame(&context, vec![], &mut render);
    let (output, _) = content_frame(&context, vec![], &mut render);
    let html = position(&output, "<h1>Hello</h1>");
    let javascript = position(&output, "document.title = 'ready';");
    assert!(html.y < 100., "code must follow its header without a gap");
    assert!(javascript.y > html.y && javascript.y - html.y < 130.);
    for label in ["预览", "复制代码"] {
        let button = position(&output, label);
        assert!(button.x > 0. && button.x < 610. && button.y < html.y);
    }
}

#[test]
fn long_code_wraps_and_uses_only_the_conversation_scrollbar() {
    let context = egui::Context::default();
    #[cfg(target_os = "macos")]
    crate::ui::layout::scroll::enable_native(&context, true);
    let source = format!(
        "// {}\n{}",
        "长行".repeat(300),
        "let value = 42;\n".repeat(100)
    );
    let mut area = None;
    let mut render = |ui: &mut egui::Ui, preview: &mut Option<PreviewRequest>| {
        area = Some(crate::ui::layout::scroll::show(
            ui,
            "conversation",
            egui::ScrollArea::vertical().auto_shrink([false, false]),
            |ui| code(ui, &source, "rust", None, preview),
        ));
    };
    content_frame(&context, vec![], &mut render);
    #[cfg(target_os = "macos")]
    let _ = crate::ui::layout::scroll::take_regions(&context);
    let (output, _) = content_frame(&context, vec![], &mut render);
    let code = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == source => Some(text),
            _ => None,
        })
        .unwrap();
    assert!(
        code.galley.size().y > 1000.,
        "all code lines must contribute to the conversation height"
    );
    assert!(
        code.galley.size().x <= 600.,
        "long lines must wrap within the window"
    );
    assert!(
        code.galley
            .job
            .sections
            .iter()
            .all(|section| section.format.font_id.size == CODE_FONT_SIZE)
    );
    let area = area.unwrap();
    assert!(area.content_size.y >= code.galley.size().y);
    #[cfg(target_os = "macos")]
    {
        let regions = crate::ui::layout::scroll::take_regions(&context);
        assert_eq!(regions.len(), 1, "no nested code scrollbar");
        assert_eq!(regions[0].id, area.id);
    }
}

#[test]
fn edits_show_red_green_lines_and_preview_and_copy_the_updated_source() {
    let context = egui::Context::default();
    context.set_theme(egui::Theme::Light);
    let change = FileChange {
        path: "page.html".into(),
        before: Some(format!("<h1>{}</h1>\n", "旧内容".repeat(150))),
        after: format!("<h1>{}</h1>\n", "新内容".repeat(150)),
    };
    let mut render =
        |ui: &mut egui::Ui, preview: &mut Option<PreviewRequest>| file_change(ui, &change, preview);
    content_frame(&context, vec![], &mut render);
    let (output, _) = content_frame(&context, vec![], &mut render);
    let code = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text.contains("-<h1>") => Some(text),
            _ => None,
        })
        .unwrap();
    assert!(
        code.galley
            .job
            .sections
            .iter()
            .any(|section| section.format.color == ADDED_TEXT)
    );
    assert!(
        code.galley
            .job
            .sections
            .iter()
            .any(|section| section.format.color == REMOVED_TEXT)
    );
    let backgrounds: Vec<_> = output
        .shapes
        .iter()
        .flat_map(|shape| match &shape.shape {
            egui::Shape::Vec(shapes) => shapes.as_slice(),
            _ => &[],
        })
        .filter_map(|shape| match shape {
            egui::Shape::Rect(rect)
                if rect.fill == ADDED_BACKGROUND || rect.fill == REMOVED_BACKGROUND =>
            {
                Some(rect)
            }
            _ => None,
        })
        .collect();
    assert!(
        backgrounds.len() > 2,
        "wrapped continuations must keep their change color"
    );
    assert!(
        backgrounds
            .iter()
            .all(|background| background.rect.width() <= 600.
                && background.rect.width() > 400.
                && background.rect.left() < 24.)
    );
    let (_, preview) = content_frame(&context, click(position(&output, "预览")), &mut render);
    assert_eq!(preview.unwrap().html, change.after);
    let copy_position = position(&output, "复制代码");
    let (output, _) = content_frame(&context, click(copy_position), &mut render);
    assert!(output.platform_output.commands.iter().any(
        |command| matches!(command, egui::OutputCommand::CopyText(text) if text == &change.after)
    ));
    let (output, _) = content_frame(&context, vec![], &mut render);
    assert_eq!(
        position(&output, "已复制"),
        copy_position,
        "feedback must keep the button in place"
    );
    let (output, _) = frame(&context, "```diff\n-old\n+new\n```", vec![]);
    assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
        egui::Shape::Text(text) if text.galley.job.text == "-old\n+new\n"
            && text.galley.job.sections.iter().any(|section| section.format.color == ADDED_TEXT))));
}

#[test]
fn a_page_opens_in_the_browser_from_a_file_marked_as_utf8() {
    let context = egui::Context::default();
    let page = "```html\n<h1>图表</h1><script src=\"https://cdn.example/chart.js\"></script>\n```";
    frame(&context, page, vec![]);
    let (output, _) = frame(&context, page, vec![]);
    let (output, _) = frame(&context, page, click(position(&output, "浏览器")));
    let url = output
        .platform_output
        .commands
        .iter()
        .find_map(|command| match command {
            egui::OutputCommand::OpenUrl(open) => Some(open.url.clone()),
            _ => None,
        })
        .expect("the page opens in the browser");
    let path = reqwest::Url::parse(&url)
        .unwrap()
        .to_file_path()
        .expect("a file address");
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(saved.starts_with('\u{feff}'), "{saved}");
    assert!(saved.contains("<h1>图表</h1>") && saved.contains("chart.js"));
    // A block that is not a page has no such button.
    let (output, _) = frame(&context, "```rust\nfn main() {}\n```", vec![]);
    assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape,
            egui::Shape::Text(text) if text.galley.job.text == "浏览器")));
}

#[test]
fn only_code_short_enough_to_draw_at_once_is_highlighted() {
    let context = egui::Context::default();
    let sections = |source: &str| {
        let mut render = |ui: &mut egui::Ui, preview: &mut Option<PreviewRequest>| {
            code(ui, source, "rust", None, preview)
        };
        content_frame(&context, vec![], &mut render);
        let (output, _) = content_frame(&context, vec![], &mut render);
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == source => {
                    Some(text.galley.job.sections.len())
                }
                _ => None,
            })
            .unwrap()
    };
    let line = "let value: u32 = compute(42); // note\n";
    assert!(sections(&line.repeat(10)) > 10, "short code is highlighted");
    assert_eq!(sections(&line.repeat(5000)), 1, "long code is shown plain");
}

#[test]
fn a_selection_through_a_code_block_copies_its_code_and_not_its_header() {
    let context = egui::Context::default();
    let source = "前文\n\n```rust\nlet answer = 42;\n```\n\n后文";
    let run = |events: Vec<egui::Event>| frame(&context, source, events).0;
    let output = run(vec![]);
    let rect = |label: &str| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == label => {
                    Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
                }
                _ => None,
            })
            .unwrap()
    };
    let start = rect("前文").left_center() + egui::vec2(0.5, 0.);
    let end = rect("后文").right_center() - egui::vec2(0.5, 0.);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    run(vec![egui::Event::PointerMoved(start), button(start, true)]);
    run(vec![egui::Event::PointerMoved(end)]);
    run(vec![button(end, false)]);
    let output = run(vec![egui::Event::Copy]);
    let copied = output
        .platform_output
        .commands
        .iter()
        .find_map(|command| match command {
            egui::OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        })
        .expect("a copy");
    assert!(copied.starts_with("前文"), "{copied:?}");
    assert!(copied.contains("let answer = 42;"), "{copied:?}");
    assert!(copied.ends_with("后文"), "{copied:?}");
    assert!(!copied.contains("rust"), "{copied:?}");
}

#[test]
fn a_code_block_out_of_view_is_highlighted_only_once_it_is_shown() {
    use super::code_block::HIGHLIGHTED;
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    let code = "```rust\nfn main() {\n    let answer = 42; // the answer\n    println!(\"{answer}\");\n}\n```";
    let below = format!(
        "{}{code}",
        "A paragraph of prose before the code.\n\n".repeat(60)
    );
    HIGHLIGHTED.with(|count| count.set(0));
    frame(&context, &below, vec![]);
    frame(&context, &below, vec![]);
    assert_eq!(
        HIGHLIGHTED.with(std::cell::Cell::get),
        0,
        "a block below the view is laid out plain"
    );
    frame(&context, code, vec![]);
    assert!(
        HIGHLIGHTED.with(std::cell::Cell::get) > 0,
        "a block in view is highlighted"
    );

    // Laid out plain, a block takes the room it takes highlighted, so the page does not
    // move when it is scrolled to.
    let _ = context.run(egui::RawInput::default(), |context| {
        egui::CentralPanel::default().show(context, |ui| {
            let font = egui::FontId::monospace(13.);
            ui.style_mut()
                .text_styles
                .insert(egui::TextStyle::Monospace, font.clone());
            let theme = egui_extras::syntax_highlighting::CodeTheme::from_style(ui.style());
            let source = "/// A comment, *emphasized* in some themes.\nfn main() { let text = \"a string that runs on and on past the width of the column\"; }\n";
            for language in ["rs", "py", "js", "md"] {
                let mut job = egui_extras::syntax_highlighting::highlight(
                    ui.ctx(),
                    ui.style(),
                    &theme,
                    source,
                    language,
                );
                job.wrap.max_width = 240.;
                let plain = egui::text::LayoutJob::simple(
                    source.into(),
                    font.clone(),
                    egui::Color32::WHITE,
                    240.,
                );
                let (highlighted, plain) =
                    ui.fonts(|fonts| (fonts.layout_job(job), fonts.layout_job(plain)));
                assert_eq!(highlighted.size(), plain.size(), "{language}");
            }
        });
    });
}

#[test]
fn a_file_change_is_compared_once_and_not_again_when_it_comes_back_into_view() {
    let context = egui::Context::default();
    let before: String = (0..3000).map(|line| format!("line {line}\n")).collect();
    let after = before.replace("line 1", "row 1");
    let compare = |context: &egui::Context, show: bool| {
        let mut diff = None;
        let _ = context.run(egui::RawInput::default(), |context| {
            egui::CentralPanel::default().show(context, |ui| {
                if show {
                    diff = Some(super::text_diff(ui, &before, &after));
                }
            });
        });
        diff
    };
    let first = compare(&context, true).unwrap();
    assert!(first.added > 0 && first.removed > 0);
    // Out of view for a few frames, as when its reply is scrolled away.
    compare(&context, false);
    compare(&context, false);
    let again = compare(&context, true).unwrap();
    assert!(std::sync::Arc::ptr_eq(&first, &again));
}

#[test]
fn code_can_be_saved_as_a_file_named_for_its_language_but_a_file_change_cannot() {
    let context = egui::Context::default();
    let drawn = |output: &egui::FullOutput, label: &str| {
        output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == label)
        })
    };
    let reply = "```python\nprint('hi')\n```";
    frame(&context, reply, vec![]);
    let (output, _) = frame(&context, reply, vec![]);
    assert!(drawn(&output, "保存…"));
    // A file's change is already a file.
    let change = FileChange {
        path: "notes.txt".into(),
        before: Some("old\n".into()),
        after: "new\n".into(),
    };
    let mut render =
        |ui: &mut egui::Ui, preview: &mut Option<PreviewRequest>| file_change(ui, &change, preview);
    content_frame(&context, vec![], &mut render);
    let (output, _) = content_frame(&context, vec![], &mut render);
    assert!(!drawn(&output, "保存…"));
    for (language, extension) in [
        ("python", "py"),
        ("rust", "rs"),
        ("typescript", "ts"),
        ("bash", "sh"),
        ("toml", "toml"),
        ("csv", "csv"),
        ("text", "txt"),
        ("objective-c", "m"),
        ("my lang!", "txt"),
    ] {
        assert_eq!(super::super::language::extension(language), extension);
    }
}
