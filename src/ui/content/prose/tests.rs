use super::*;
use crate::ui::theme::{FONT_SIZE, MESSAGE_LINE_HEIGHT};

#[test]
fn emoji_variation_selectors_stay_in_the_text_without_drawing_extra_glyphs() {
    let context = egui::Context::default();
    #[cfg(target_os = "macos")]
    crate::platform::macos::apply_system_fonts(&context).unwrap();
    let headings = ["⚠\u{fe0f} 注意事项", "✈\u{fe0e} 行程", "漢\u{e0100} 标题"];
    let paragraph = "普通 ⚠\u{fe0f} 内容\n更多 ✈\u{fe0e} 文本 与 ⚙\u{fe0f} 链接";
    let mut source = headings
        .iter()
        .map(|text| format!("## {text}\n\n"))
        .collect::<String>();
    source.push_str("普通 ⚠\u{fe0f} 内容  \n更多 ✈\u{fe0e} 文本 与 [⚙\u{fe0f} 链接](https://example.com/settings)");
    let output = context.run(egui::RawInput::default(), |context| {
        egui::CentralPanel::default().show(context, |ui| show(ui, &source));
    });
    for heading in headings.into_iter().chain([paragraph]) {
        let galley = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == heading => Some(&text.galley),
                _ => None,
            })
            .expect("the original heading text must be preserved for selection and copy");
        let selectors: Vec<_> = galley
            .rows
            .iter()
            .flat_map(|row| &row.glyphs)
            .filter(
                |glyph| matches!(glyph.chr, '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}'),
            )
            .collect();
        let expected_selectors = heading
            .chars()
            .filter(|character| matches!(character, '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}'))
            .count();
        assert_eq!(selectors.len(), expected_selectors);
        for glyph in selectors {
            assert!(
                glyph.uv_rect.is_nothing(),
                "selector {:?} must not draw a missing-glyph box",
                glyph.chr
            );
            assert_eq!(
                glyph.advance_width, 0.,
                "selectors must not leave an extra gap"
            );
        }
    }
}

#[test]
fn wrapped_and_explicit_lines_keep_spacing_formatting_and_clickable_links() {
    let context = egui::Context::default();
    #[cfg(target_os = "macos")]
    crate::platform::macos::apply_system_fonts(&context).unwrap();
    let source = format!(
        "普通 ⚠\u{fe0f} **加粗** 与 *斜体*、`代码`、**`强调代码`** 和 [⚙\u{fe0f} 链接](https://example.com)。{}  \n下一行。\n\n- 列表{}",
        "文字".repeat(60),
        "内容".repeat(30)
    );
    let run = |events| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(360., 900.),
                )),
                events,
                ..Default::default()
            },
            |context| {
                egui::CentralPanel::default().show(context, |ui| show(ui, &source));
            },
        )
    };
    run(vec![]);
    let output = run(vec![]);
    let paragraphs: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text)
                if text.galley.job.text.contains("普通")
                    || text.galley.job.text.starts_with("列表") =>
            {
                Some(text)
            }
            _ => None,
        })
        .collect();
    assert_eq!(paragraphs.len(), 2);
    for paragraph in &paragraphs {
        assert!(paragraph.galley.rows.len() > 1);
        assert!(
            paragraph
                .galley
                .rows
                .windows(2)
                .all(|rows| rows[1].rect.top() - rows[0].rect.top() >= MESSAGE_LINE_HEIGHT - 1.)
        );
        assert!(
            paragraph
                .galley
                .job
                .sections
                .iter()
                .all(|section| section.format.font_id.size == FONT_SIZE)
        );
    }
    let paragraph = paragraphs[0];
    for label in ["加粗", "强调代码"] {
        let format = &paragraph
            .galley
            .job
            .sections
            .iter()
            .find(|section| &paragraph.galley.job.text[section.byte_range.clone()] == label)
            .unwrap()
            .format;
        assert_eq!(
            format.background,
            egui::Color32::TRANSPARENT,
            "bold text must have no highlight background"
        );
        #[cfg(target_os = "macos")]
        assert_eq!(
            format.font_id.family,
            egui::FontFamily::Name(crate::ui::theme::STRONG_FONT_FAMILY.into())
        );
    }
    let code = &paragraph
        .galley
        .job
        .sections
        .iter()
        .find(|section| &paragraph.galley.job.text[section.byte_range.clone()] == "代码")
        .unwrap()
        .format;
    assert_eq!(code.font_id.family, egui::FontFamily::Monospace);
    assert_eq!(code.background, egui::Color32::TRANSPARENT);
    assert!(paragraph.galley.job.text.contains("\n下一行。"));
    assert!(
        paragraph
            .galley
            .job
            .sections
            .iter()
            .any(|section| section.format.italics)
    );
    let glyph = paragraph
        .galley
        .rows
        .iter()
        .flat_map(|row| &row.glyphs)
        .find(|glyph| {
            paragraph.galley.job.sections[glyph.section_index as usize]
                .format
                .color
                == context.style().visuals.hyperlink_color
        })
        .unwrap();
    let position = paragraph.pos + glyph.logical_rect().center().to_vec2();
    let output = run(vec![
        egui::Event::PointerMoved(position),
        egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        },
        egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        },
    ]);
    assert!(
        output
            .platform_output
            .commands
            .iter()
            .any(|command| matches!(command,
        egui::OutputCommand::OpenUrl(url) if url.url == "https://example.com"))
    );
}

#[test]
fn wrapped_rows_land_on_whole_physical_pixels_at_every_configured_size() {
    use crate::domain::settings::Preferences;
    // egui rasterises without hinting, so a fractional line height offsets every
    // successive baseline by a sub-pixel amount and each row gets resampled. The
    // sliders in Settings -> General can produce font sizes 12-22 against spacings
    // 1.2-2.0 in 0.05 steps, and most of those products are fractional, so the
    // snapping has to happen where the height is applied, not in the constant.
    let source = "这是一段足够长的正文".to_owned() + &"，会在内容宽度内换行".repeat(12) + "。";
    for scale in [1.0_f32, 1.25, 2.0] {
        for font in [12.0_f32, 15.0, 16.5, 22.0] {
            for spacing in [1.2_f32, 1.65, 1.75, 2.0] {
                let context = egui::Context::default();
                context.set_pixels_per_point(scale);
                #[cfg(target_os = "macos")]
                crate::platform::macos::apply_system_fonts(&context).unwrap();
                let preferences = Preferences {
                    font_size: font,
                    line_spacing: spacing,
                    ..Default::default()
                };
                let run = || {
                    context.run(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(360., 900.),
                            )),
                            ..Default::default()
                        },
                        |context| {
                            context.data_mut(|data| {
                                data.insert_temp(egui::Id::new("ui-preferences"), preferences)
                            });
                            egui::CentralPanel::default().show(context, |ui| show(ui, &source));
                        },
                    )
                };
                run();
                let output = run();
                let wrapped = output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.rows.len() > 1 => {
                            Some(text.galley.clone())
                        }
                        _ => None,
                    })
                    .expect("the paragraph must wrap to more than one row");
                for rows in wrapped.rows.windows(2) {
                    let step = (rows[1].rect.top() - rows[0].rect.top()) * scale;
                    // egui applies its own quantisation to row heights on top of the
                    // requested value, which leaves residue around 1/32 px at
                    // non-integer scales. What matters is that the request itself no
                    // longer carries a large fraction: the old 15 x 1.65 = 24.75
                    // contributed 0.75 px per row, so by the third line the baseline
                    // had drifted more than two whole pixels.
                    let fraction = (step - step.round()).abs();
                    assert!(
                        fraction < 0.1,
                        "row step {step} physical px drifts {fraction} at scale                          {scale}, font {font}, spacing {spacing}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_single_line_break_starts_a_new_line_without_a_gap() {
    let context = egui::Context::default();
    let source = "The tide keeps time with patient hands,\nand writes its name on shifting sands.\n\n第一行\n第二行";
    let run = || {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 600.),
                )),
                ..Default::default()
            },
            |context| {
                egui::CentralPanel::default().show(context, |ui| show(ui, source));
            },
        )
    };
    run();
    let output = run();
    let texts: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.job.text.clone()),
            _ => None,
        })
        .collect();
    assert!(
        texts.contains(
            &"The tide keeps time with patient hands,\nand writes its name on shifting sands."
                .to_owned()
        ),
        "{texts:?}"
    );
    assert!(texts.contains(&"第一行\n第二行".to_owned()), "{texts:?}");
}

#[test]
fn latex_delimiters_become_dollars_in_place_outside_code_only() {
    let convert = details::latex_delimiters;
    // Every byte keeps its place, so offsets into the reply stay right.
    for source in [
        "a \\[x^2\\] b",
        "see \\( a_1 \\) here",
        "`\\(x\\)` and \\\\[x^2\\]",
        "```\n\\[x^2\\]\n```",
        "\\[1\\] and \\(\\)",
        "open \\[x^2 with no end",
        "\\[a\n\nb^2\\]",
    ] {
        assert_eq!(convert(source).len(), source.len(), "{source}");
    }
    assert_eq!(convert("a \\[x^2\\] b"), "a $$x^2$$ b");
    assert_eq!(convert("see \\( a_1 \\) here"), "see ${ a_1 }$ here");
    // Code, escaped backslashes, citations, empty or unclosed brackets and brackets
    // across paragraphs are left alone.
    for source in [
        "`\\(x\\)` and \\\\[x^2\\]",
        "```\n\\[x^2\\]\n```",
        "\\[1\\] and \\(\\)",
        "open \\[x^2 with no end",
        "\\[a\n\nb^2\\]",
        "group with \\( and \\) in a regex",
    ] {
        assert_eq!(convert(source), source);
    }
    assert_eq!(convert("\\(x\\), \\(f(t)\\)"), "${x}$, ${f(t)}$");
}

#[test]
fn chinese_emphasis_with_punctuation_just_inside_its_markers_is_still_emphasis() {
    fn marked(nodes: &[tree::Node<'_>], found: &mut Vec<(&'static str, String)>) {
        for node in nodes {
            let kind = match &node.event {
                pulldown_cmark::Event::Start(pulldown_cmark::Tag::Strong) => Some("strong"),
                pulldown_cmark::Event::Start(pulldown_cmark::Tag::Emphasis) => Some("em"),
                pulldown_cmark::Event::Start(pulldown_cmark::Tag::Strikethrough) => Some("strike"),
                _ => None,
            };
            if let Some(kind) = kind {
                found.push((kind, tree::text(&node.children)));
            }
            marked(&node.children, found);
        }
    }
    let read = |source: &str| {
        let nodes = details::parse(source, 0, 0);
        let mut found = Vec::new();
        marked(&nodes, &mut found);
        (found, tree::text(&nodes))
    };
    for (source, kind, inner, whole) in [
        ("- **优点：**速度快", "strong", "优点：", "优点：速度快"),
        ("**注意：**这个方法", "strong", "注意：", "注意：这个方法"),
        (
            "1. **安装依赖（可选）**然后运行",
            "strong",
            "安装依赖（可选）",
            "安装依赖（可选）然后运行",
        ),
        (
            "这是一个**“重要”**的概念",
            "strong",
            "“重要”",
            "这是一个“重要”的概念",
        ),
        ("*斜体：*文字", "em", "斜体：", "斜体：文字"),
        ("~~删除：~~文字", "strike", "删除：", "删除：文字"),
        ("**注意:**这个", "strong", "注意:", "注意:这个"),
        (
            "**注意：**API 已更新",
            "strong",
            "注意：",
            "注意：API 已更新",
        ),
        ("这是**🔥热门**内容", "strong", "🔥热门", "这是🔥热门内容"),
        (
            "[**说明：**见此](https://a.example)处",
            "strong",
            "说明：",
            "说明：见此处",
        ),
    ] {
        let (found, text) = read(source);
        assert_eq!(found, vec![(kind, inner.to_owned())], "{source}");
        assert_eq!(text, whole, "{source}");
    }
    // Code, math, an escaped mark and English read just as CommonMark has them.
    for source in [
        "`**注意：**这个`",
        "$**注意：**这个$",
        "**注意\\.**这个",
        "**foo.**bar",
        "```\n**注意：**这个\n```",
    ] {
        let (found, text) = read(source);
        assert!(found.is_empty(), "{source}: {found:?}");
        assert!(text.contains("**"), "{source}: {text}");
    }
}

#[test]
fn replies_that_tripped_the_markdown_parser_are_read_and_drawn() {
    // A definition list in a quote panicked in pulldown-cmark, and `<detailſ>` was taken
    // for `<details>` and cut inside its `ſ`: either closed the window whenever the chat
    // that held it was shown, at every start if it was the one open.
    let replies = [
        "> Term\n> : Definition\n\nnext paragraph",
        ">x\n>:\ny",
        " >]\r>:",
        "Here you go:\n\n<detailſ>\nhidden\n</details>\n",
        "<DETAILſ open>\nhidden\n</details>",
    ];
    let context = egui::Context::default();
    for reply in replies {
        // Read without the fallback, which would hide a panic.
        assert!(!details::parse(reply, 0, 0).is_empty(), "{reply:?}");
        let _ = context.run(egui::RawInput::default(), |context| {
            egui::CentralPanel::default().show(context, |ui| show(ui, reply));
        });
    }
    assert!(shown_text(replies[0]).contains("next paragraph"));
    // `<detailſ>` folds nothing away.
    assert!(shown_text(replies[3]).contains("hidden"));
    assert!(shown_text(replies[4]).contains("hidden"));
}
