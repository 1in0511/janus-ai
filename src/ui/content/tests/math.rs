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
                if let egui::Shape::Rect(rect) = &shape.shape {
                    if rect.brush.is_some() {
                        assert!(rect.rect.right() <= width - 7., "formula must not overflow");
                        assert_eq!(rect.fill, context.style().visuals.text_color());
                    }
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
