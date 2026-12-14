use super::*;

fn link_points(output: &egui::FullOutput, label: &str) -> Vec<egui::Pos2> {
    let mut points = Vec::new();
    for shape in &output.shapes {
        if let egui::Shape::Text(text) = &shape.shape {
            for (index, section) in text.galley.job.sections.iter().enumerate() {
                if &text.galley.job.text[section.byte_range.clone()] == label
                    && section.format.underline.width > 0.
                {
                    for row in &text.galley.rows {
                        if let Some(glyph) = row
                            .glyphs
                            .iter()
                            .find(|glyph| glyph.section_index as usize == index)
                        {
                            points.push(text.pos + glyph.logical_rect().center().to_vec2());
                        }
                    }
                }
            }
        }
    }
    points
}

#[test]
fn bare_and_inline_code_web_addresses_open_their_exact_destination() {
    let cases = [
        (
            "服务地址：http://127.0.0.1:8000，点击打开。",
            "http://127.0.0.1:8000",
        ),
        ("打开 `http://localhost:5173`。", "http://localhost:5173"),
        ("**http://[::1]:8000/docs**", "http://[::1]:8000/docs"),
        (
            "查看 https://example.com/search?a=1&amp;b=2#result。",
            "https://example.com/search?a=1&b=2#result",
        ),
        (
            "访问（https://example.com/docs_(intro)）。",
            "https://example.com/docs_(intro)",
        ),
    ];
    for (source, target) in cases {
        for streaming in [false, true] {
            let context = egui::Context::default();
            crate::ui::theme::apply(&context);
            let render = |events| {
                content_frame(&context, events, |ui, preview| {
                    if streaming {
                        streaming_message(ui, source, true, preview);
                    } else {
                        message(ui, source, preview);
                    }
                })
                .0
            };
            render(vec![]);
            let output = render(vec![]);
            let points = link_points(&output, target);
            assert!(!points.is_empty(), "missing clickable address: {source}");
            for point in points {
                assert_eq!(
                    render(vec![egui::Event::PointerMoved(point)])
                        .platform_output
                        .cursor_icon,
                    egui::CursorIcon::PointingHand
                );
                let clicked = render(click(point));
                let opened: Vec<_> = clicked
                    .platform_output
                    .commands
                    .iter()
                    .filter_map(|command| match command {
                        egui::OutputCommand::OpenUrl(url) => Some(url.url.as_str()),
                        _ => None,
                    })
                    .collect();
                assert_eq!(opened, [target]);
            }
        }
    }
}

#[test]
fn explicit_links_keep_their_destination_and_fenced_code_stays_literal() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    let label = "http://127.0.0.1:8000";
    let source = format!("[{label}](https://example.com/actual)");
    let (output, _) = frame(&context, &source, vec![]);
    let point = link_points(&output, label)[0];
    let (clicked, _) = frame(&context, &source, click(point));
    assert!(clicked.platform_output.commands.iter().any(|command| matches!(command, egui::OutputCommand::OpenUrl(url) if url.url == "https://example.com/actual")));
    let source = format!("```text\n{label}\n```");
    let (code, _) = frame(&context, &source, vec![]);
    assert!(link_points(&code, label).is_empty());
    let point = code
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text.contains(label) => {
                let glyph = text.galley.rows.first()?.glyphs.first()?;
                Some(text.pos + glyph.logical_rect().center().to_vec2())
            }
            _ => None,
        })
        .unwrap();
    let (clicked, _) = frame(&context, &source, click(point));
    assert!(
        !clicked
            .platform_output
            .commands
            .iter()
            .any(|command| matches!(command, egui::OutputCommand::OpenUrl(_)))
    );
}

#[test]
fn wrapped_bare_links_work_on_every_visual_line() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    let target = format!("http://127.0.0.1:8000/{}?q=janus", "segment/".repeat(45));
    let source = format!("| Preview |\n|---|\n| {target} |");
    frame(&context, &source, vec![]);
    let (output, _) = frame(&context, &source, vec![]);
    let points = link_points(&output, &target);
    assert!(points.len() > 1);
    for point in points {
        let (clicked, _) = frame(&context, &source, click(point));
        assert!(clicked.platform_output.commands.iter().any(
            |command| matches!(command, egui::OutputCommand::OpenUrl(url) if url.url == target)
        ));
    }
}

#[test]
fn only_web_and_mail_links_open_and_other_schemes_stay_inert() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    let source = "[本地文件](file:///etc/passwd) [脚本](javascript:alert(1)) [应用](vscode://file/etc/passwd) [相对路径](docs/readme.md) [网页](https://example.com/safe) [邮件](mailto:someone@example.com)";
    frame(&context, source, vec![]);
    let (output, _) = frame(&context, source, vec![]);
    for (label, expected) in [
        ("本地文件", None),
        ("脚本", None),
        ("应用", None),
        ("相对路径", None),
        ("网页", Some("https://example.com/safe")),
        ("邮件", Some("mailto:someone@example.com")),
    ] {
        let point = link_points(&output, label)[0];
        let (clicked, _) = frame(&context, source, click(point));
        let opened: Vec<_> = clicked
            .platform_output
            .commands
            .iter()
            .filter_map(|command| match command {
                egui::OutputCommand::OpenUrl(url) => Some(url.url.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(opened, Vec::from_iter(expected), "{label}");
    }
}

#[test]
fn a_screen_reader_names_each_link_by_its_words() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    let source = "Read [the guide](https://example.com/guide) or https://example.com/raw";
    frame(&context, source, vec![]);
    let (output, _) = frame(&context, source, vec![]);
    let mut links: Vec<String> = output
        .platform_output
        .accesskit_update
        .as_ref()
        .expect("accessibility tree")
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == egui::accesskit::Role::Link)
        .filter_map(|(_, node)| node.label().map(str::to_owned))
        .collect();
    links.sort();
    assert_eq!(links, ["https://example.com/raw", "the guide"]);
}
