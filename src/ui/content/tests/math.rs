use super::*;

fn render(context: &egui::Context, source: &str, width: f32) -> egui::FullOutput {
    context.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 900.),
            )),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                message(ui, source, &mut None);
            });
        },
    )
}

#[test]
fn formulas_are_local_graphics_inline_with_text_and_in_separate_display_blocks() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    egui_extras::install_image_loaders(&context);
    let source =
        "Before $E = mc^2$ after.\n\n$$\n\\int_0^1 x^2 \\, dx = \\frac{1}{3}\n$$\n\nFollowing";
    render(&context, source, 600.);
    let output = render(&context, source, 600.);
    let images: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Rect(rect) if rect.brush.is_some() => Some(rect),
            _ => None,
        })
        .collect();
    assert_eq!(
        images.len(),
        2,
        "both math forms must paint real glyph outlines"
    );
    let paragraph = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text.starts_with("Before") => Some(text),
            _ => None,
        })
        .unwrap();
    assert!(paragraph.galley.job.text.ends_with(" after."));
    assert_eq!(paragraph.galley.rows.len(), 1);
    let inline = images[0].rect;
    assert!(
        inline.center().y > paragraph.pos.y
            && inline.center().y < paragraph.pos.y + paragraph.galley.size().y
    );
    assert!(images[1].rect.top() > inline.bottom());
    assert!(position(&output, "Following").y > images[1].rect.bottom());
}

#[test]
fn equations_fit_narrow_pages_follow_the_theme_and_invalid_input_stays_readable() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    egui_extras::install_image_loaders(&context);
    let source = format!(
        "Before $\\sqrt{{\\frac{{a_1^2}}{{b_2}}}}$ after.\n\n$$\n{}\n$$\n\n$\\unknown{{x}}$",
        "a+b+c+d+".repeat(20)
    );
    {
        for width in [600., 240., 480.] {
            render(&context, &source, width);
            let output = render(&context, &source, width);
            for shape in &output.shapes {
                if let egui::Shape::Rect(rect) = &shape.shape
                    && rect.brush.is_some()
                {
                    assert!(rect.rect.right() <= width - 7., "formula must not overflow");
                    assert_eq!(rect.fill, context.style().visuals.text_color());
                }
            }
            assert!(output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text.contains(r"\unknown{x}"))));
        }
    }
}

fn texts(output: &egui::FullOutput) -> String {
    output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.job.text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("|")
}

fn formulas(output: &egui::FullOutput) -> usize {
    output
        .shapes
        .iter()
        .filter(|shape| matches!(&shape.shape, egui::Shape::Rect(rect) if rect.brush.is_some()))
        .count()
}

#[test]
fn latex_brackets_are_formulas_and_prices_citations_and_code_stay_text() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    egui_extras::install_image_loaders(&context);
    let source = "It costs $50-$100 a month.\n\n\\[\n\\sum_{k=1}^n k = \\frac{n(n+1)}{2}\n\\]\n\nHere \\( a_1 \\) is the first term, as in \\[1\\].\n\nWrite `\\(x\\)` in a regex.";
    render(&context, source, 600.);
    let output = render(&context, source, 600.);
    assert_eq!(formulas(&output), 2, "{}", texts(&output));
    let text = texts(&output);
    assert!(text.contains("It costs $50-$100 a month."), "{text}");
    assert!(text.contains("as in [1]."), "{text}");
    assert!(text.contains("\\(x\\)"), "{text}");
    assert!(!text.contains("sum_"), "{text}");
}

#[test]
fn dashes_and_rules_stay_as_written() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    let source = "---\ntitle: notes\n---\n\nRun cargo build --release -- \"quoted\" ...";
    render(&context, source, 600.);
    let text = texts(&render(&context, source, 600.));
    assert!(text.contains("title: notes"), "{text}");
    assert!(
        text.contains("cargo build --release -- \"quoted\" ..."),
        "{text}"
    );
}

#[test]
fn inline_formulas_take_their_width_without_filling_the_font_atlas() {
    let source: String = (1..40)
        .map(|n| {
            format!("Term $\\sum_{{k=1}}^{{{n}}} \\frac{{a_k + b_k}}{{c_k - d_k}} = {n}$ next.\n\n")
        })
        .collect();
    let fill = |source: &str| {
        let context = egui::Context::default();
        crate::ui::theme::apply(&context);
        egui_extras::install_image_loaders(&context);
        render(&context, source, 900.);
        let output = render(&context, source, 900.);
        (context.fonts(|fonts| fonts.font_atlas_fill_ratio()), output)
    };
    let (with_formulas, output) = fill(&source);
    let (plain, _) = fill(&source.replace('$', ""));
    // Each formula used to make a font as large as it is wide, whose replacement glyph
    // went into the atlas: 39 of them filled a quarter of it.
    assert!(with_formulas <= plain * 1.5, "{with_formulas} vs {plain}");
    // The formula sits in its slot, with " next." after it and no overlap.
    let row = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text.starts_with("Term") => Some(text),
            _ => None,
        })
        .unwrap();
    let formula = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Rect(rect) if rect.brush.is_some() => Some(rect.rect),
            _ => None,
        })
        .unwrap();
    let glyphs = &row.galley.rows[0].glyphs;
    let next = glyphs.iter().find(|glyph| glyph.chr == 'n').unwrap();
    assert!(formula.width() > 60.);
    assert!(formula.right() <= row.pos.x + next.pos.x - 2.);
    assert!(formula.right() >= row.pos.x + next.pos.x - 12.);
}

#[test]
fn formula_pictures_out_of_view_for_a_while_are_let_go() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    egui_extras::install_image_loaders(&context);
    let frame = |time: f64, show: bool| {
        let _ = context.run(
            egui::RawInput {
                time: Some(time),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    if show {
                        message(ui, "Area $\\pi r^2$ here.", &mut None);
                    }
                });
                crate::ui::pictures::release_unseen(ctx);
            },
        );
    };
    let textures = || -> usize {
        let loaders = context.loaders();
        loaders.texture.lock().iter().map(|l| l.byte_size()).sum()
    };
    frame(0., true);
    frame(0.1, true);
    assert!(textures() > 0);
    frame(10., false);
    assert!(textures() > 0, "kept for a while");
    frame(40., false);
    assert_eq!(textures(), 0);
    frame(41., true);
    frame(41.1, true);
    assert!(textures() > 0, "drawn again, it loads again");
}

#[test]
fn copying_a_selection_with_inline_formulas_copies_them_as_written() {
    let context = egui::Context::default();
    let source = "Before $E = mc^2$ after $x$ end.\n\nThen $y^2$ last.";
    let run = |events: Vec<egui::Event>| {
        content_frame(&context, events, |ui, request| message(ui, source, request)).0
    };
    let output = run(vec![]);
    let rect = |starts: &str| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text.starts_with(starts) => {
                    Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
                }
                _ => None,
            })
            .unwrap()
    };
    let start = rect("Before").left_center() + egui::vec2(0.5, 0.);
    let end = rect("Then").right_center() - egui::vec2(0.5, 0.);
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
    assert!(
        copied.starts_with("Before $E = mc^2$ after $x$ end."),
        "{copied:?}"
    );
    assert!(copied.ends_with("Then $y^2$ last."), "{copied:?}");
    assert!(!copied.contains('\u{a0}'), "{copied:?}");
}

#[test]
fn bold_prices_stay_bold_and_are_not_taken_for_a_formula() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    egui_extras::install_image_loaders(&context);
    for (source, shown, formulas_left) in [
        ("Basic: **$5**\nPro: **$10**", ["$5", "$10"], 0),
        (
            "Basic costs **$5/month** and Pro **$10/month**.",
            ["$5/month", "$10/month"],
            0,
        ),
        (
            "Only **$5** where $x^2$ is the area.",
            ["$5", "is the area"],
            1,
        ),
    ] {
        render(&context, source, 600.);
        let output = render(&context, source, 600.);
        let text = texts(&output);
        assert!(!text.contains("**"), "{source:?}: {text}");
        for part in shown {
            assert!(text.contains(part), "{source:?}: {text}");
        }
        assert_eq!(formulas(&output), formulas_left, "{source:?}: {text}");
    }
}

#[test]
fn a_display_formula_in_a_table_cell_or_heading_is_drawn() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    egui_extras::install_image_loaders(&context);
    let source = "## Area $$x^2$$\n\n| Formula | Note |\n|---|---|\n| $$a^2+b^2$$ | sides |";
    render(&context, source, 600.);
    let output = render(&context, source, 600.);
    let text = texts(&output);
    assert_eq!(formulas(&output), 2, "{text}");
    assert!(!text.contains("x^2") && !text.contains("a^2"), "{text}");
}

#[test]
fn a_formula_whose_lines_start_with_a_sign_stays_one_formula() {
    // A line starting `+ ` or `- ` inside `$$` began a list, which cut the formula in
    // two and showed its pieces as text.
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    egui_extras::install_image_loaders(&context);
    let source = "The sum is\n\n$$\nf(x) = a\n+ b\n- c\n* d\n# e\n1. g\n$$\n\nand more text.";
    render(&context, source, 600.);
    let output = render(&context, source, 600.);
    let text = texts(&output);
    assert_eq!(formulas(&output), 1, "{text}");
    assert!(!text.contains('•') && !text.contains("$$"), "{text}");
    assert!(text.contains("and more text."), "{text}");

    // Code with `$$` in it, and lists after a formula, stay as they are.
    let source =
        "```text\n$$\n- not math\n```\n\n$$x$$\n\n- a real item\n\n$$\ny\n$$\n\n- another item";
    render(&context, source, 600.);
    let text = texts(&render(&context, source, 600.));
    assert!(text.contains("- not math"), "{text}");
    assert_eq!(text.matches('•').count(), 2, "{text}");
}

#[test]
fn formulas_out_of_view_are_not_drawn_into_pictures() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    crate::ui::pictures::install(&context);
    let formula =
        "Inline $x^2 + y^2 = z^2$ here.\n\n$$\n\\int_0^1 x^2 \\, dx = \\frac{1}{3}\n$$\n\n";
    let held = |context: &egui::Context| {
        context
            .loaders()
            .texture
            .lock()
            .iter()
            .map(|loader| loader.byte_size())
            .sum::<usize>()
    };
    let below = format!(
        "{}{formula}",
        "A paragraph before the formulas.\n\n".repeat(80)
    );
    render(&context, &below, 600.);
    render(&context, &below, 600.);
    assert_eq!(
        held(&context),
        0,
        "formulas below the view take no pictures"
    );
    render(&context, formula, 600.);
    let output = render(&context, formula, 600.);
    assert_eq!(formulas(&output), 2);
    assert!(held(&context) > 0, "formulas in view are drawn");
}
