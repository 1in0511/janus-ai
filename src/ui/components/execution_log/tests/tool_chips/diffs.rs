use super::*;
use crate::{domain::changes::Diff, ui::theme};

#[test]
fn file_chips_merge_real_versions_and_more_reveals_only_actual_files() {
    let mut trace = fixture();
    let mut again = tool(
        "edit",
        "编辑文件 · page.html",
        serde_json::json!({"path":"page.html"}),
        serde_json::json!({"written_bytes":30}),
    );
    again.change = Some(FileChange {
        path: "page.html".into(),
        before: Some("<h1>New</h1>\n".into()),
        after: "<h1>Final</h1>\n<p>Body</p>\n".into(),
    });
    again.changes = (0..3)
        .map(|index| FileChange {
            path: format!("extra{index}.rs"),
            before: None,
            after: "fn main() {}\n".into(),
        })
        .collect();
    trace.steps.push(again);
    let files = files::collect(&trace.steps);
    assert_eq!(files.len(), 4);
    let diff = Diff::between(files[0].before.unwrap(), files[0].after);
    assert_eq!((diff.added, diff.removed), (2, 1));
    assert!(diff.source.contains("-<h1>Old</h1>"));
    assert!(!diff.source.contains("New"));
    let context = egui::Context::default();
    let initial = advance(&context, &trace, 24);
    assert!(contains(&initial, "还有 1 个"));
    assert!(!contains(&initial, "extra2.rs"));
    frame(&context, &trace, click_tag(&initial, "还有 1 个"));
    let all = advance(&context, &trace, 24);
    assert!(contains(&all, "extra2.rs"));
    assert!(contains(&all, "收起"));
}

#[test]
fn expanded_file_chips_wrap_without_overlapping_or_covering_following_content() {
    let context = egui::Context::default();
    theme::apply(&context);
    let mut trace = fixture();
    trace.steps[1].changes = (0..7)
        .map(|index| FileChange {
            path: format!("extra_file_{index}.rs"),
            before: None,
            after: "fn main() {}\n".into(),
        })
        .collect();
    let render = |width: f32, events| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width + 16., 650.),
                )),
                events,
                ..Default::default()
            },
            |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    files::show(ui, &trace.steps, &mut None);
                    ui.label("After file changes");
                });
            },
        )
    };
    render(320., vec![]);
    let collapsed = render(320., vec![]);
    render(320., click_tag(&collapsed, "还有 5 个"));
    for width in [320., 220., 480.] {
        let output = render(width, vec![]);
        let chips: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect)
                    if rect.stroke.color == egui::Color32::from_gray(233)
                        && rect.rect.height() == 28. =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .collect();
        assert_eq!(chips.len(), 8);
        for (index, chip) in chips.iter().enumerate() {
            assert!(chip.width() > 0.);
            assert!(chip.left() >= 8. && chip.right() <= 8. + width.min(theme::TOOL_CHIPS_WIDTH));
            for other in &chips[index + 1..] {
                assert!(
                    !chip.intersects(*other),
                    "overlapping chips: {chip:?}, {other:?}"
                );
            }
            assert!(point(&output, "After file changes").y > chip.bottom());
        }
        assert!(contains(&output, "收起"));
    }
}

#[test]
fn hovering_shows_colored_diff_in_a_foreground_layer_and_click_opens_full_change() {
    let context = egui::Context::default();
    theme::apply(&context);
    egui_extras::install_image_loaders(&context);
    let trace = fixture();
    let initial = advance(&context, &trace, 24);
    let chip = point(&initial, "page.html");
    frame(&context, &trace, vec![egui::Event::PointerMoved(chip)]);
    let hovered = advance(&context, &trace, 12);
    assert!(contains(&hovered, "-<h1>Old</h1>"));
    assert!(contains(&hovered, "+<h1>New</h1>"));
    for color in [theme::DIFF_ADDED_BACKGROUND, theme::DIFF_REMOVED_BACKGROUND] {
        assert!(
            hovered
                .shapes
                .iter()
                .any(|shape| matches!(&shape.shape, egui::Shape::Rect(rect) if rect.fill == color))
        );
    }
    frame(&context, &trace, click(chip));
    frame(
        &context,
        &trace,
        vec![egui::Event::PointerMoved(egui::pos2(880., 620.))],
    );
    let full = advance(&context, &trace, 24);
    assert!(contains(&full, "-<h1>Old</h1>\n+<h1>New</h1>"));
    assert!(contains(&full, "预览"));
}

#[test]
fn diff_preview_flips_above_bottom_edge_and_stays_inside_narrow_viewports() {
    for size in [egui::vec2(900., 650.), egui::vec2(260., 180.)] {
        let screen = egui::Rect::from_min_size(egui::pos2(30., 20.), size);
        let anchor =
            egui::Rect::from_min_size(screen.max - egui::vec2(80., 50.), egui::vec2(60., 28.));
        let bounds = diff_preview::bounds(screen, anchor, egui::vec2(288., 140.));
        assert!(screen.shrink(12.).contains_rect(bounds));
        if size.y > 200. {
            assert!(bounds.bottom() < anchor.top());
        }
    }
}

#[test]
fn a_diff_hover_near_the_bottom_is_painted_above_the_chip_outside_the_parent_clip() {
    let context = egui::Context::default();
    theme::apply(&context);
    let trace = fixture();
    let render = |events| {
        context.run(
            egui::RawInput {
                time: Some(context.input(|input| input.time) + 1. / 60.),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(320., 260.),
                )),
                events,
                ..Default::default()
            },
            |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    ui.add_space(150.);
                    files::show(ui, &trace.steps, &mut None);
                });
            },
        )
    };
    render(vec![]);
    let initial = render(vec![]);
    let chip = point(&initial, "page.html");
    render(vec![egui::Event::PointerMoved(chip)]);
    let mut hovered = render(vec![]);
    for _ in 0..16 {
        hovered = render(vec![]);
    }
    for text in ["-<h1>Old</h1>", "+<h1>New</h1>"] {
        let position = point(&hovered, text);
        assert!(position.y < chip.y);
        assert!(position.x > 12. && position.x < 308.);
        assert!(position.y > 12. && position.y < 248.);
    }
}

#[test]
fn a_changed_file_can_be_shown_in_its_folder_or_its_path_copied() {
    let context = egui::Context::default();
    theme::apply(&context);
    let trace = fixture();
    crate::platform::editors::pretend_installed();
    for (item, asked) in [
        ("复制路径", FileAsk::CopyPath("page.html".into())),
        (
            crate::ui::components::workspace_picker::reveal_label(),
            FileAsk::Reveal("page.html".into()),
        ),
        ("在 Zed 中打开", FileAsk::Edit("page.html".into(), 1)),
        ("在 VS Code 中打开", FileAsk::Edit("page.html".into(), 0)),
    ] {
        // Away from the chip, so no diff shown on hover names the file too.
        frame(
            &context,
            &trace,
            vec![egui::Event::PointerMoved(egui::pos2(880., 620.))],
        );
        let initial = advance(&context, &trace, 24);
        let chip = point(&initial, "page.html");
        let mut events = click(chip);
        for event in &mut events {
            if let egui::Event::PointerButton { button, .. } = event {
                *button = egui::PointerButton::Secondary;
            }
        }
        frame(&context, &trace, events);
        let menu = advance(&context, &trace, 4);
        frame(&context, &trace, click(point(&menu, item)));
        assert_eq!(
            crate::ui::components::execution_log::take_file_ask(&context),
            Some(asked)
        );
        assert_eq!(
            crate::ui::components::execution_log::take_file_ask(&context),
            None
        );
    }
}
