use super::*;
use egui::Color32;

fn frame(
    context: &egui::Context,
    time: f64,
    events: Vec<egui::Event>,
    text: &str,
) -> (egui::Rect, egui::FullOutput) {
    let mut rect = egui::Rect::NOTHING;
    let output = context.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(360., 240.),
            )),
            time: Some(time),
            events,
            ..Default::default()
        },
        |context| {
            egui::CentralPanel::default().show(context, |ui| {
                ui.add_space(180.);
                let response = ui.button("Hover").tooltip(text);
                rect = response.rect;
            });
        },
    );
    (rect, output)
}

fn has_text(output: &egui::FullOutput, value: &str) -> bool {
    output.shapes.iter().any(
        |shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == value),
    )
}

#[test]
fn tooltip_waits_for_hover_then_wraps_with_the_shared_surface_and_leaves_no_gap() {
    let context = egui::Context::default();
    theme::apply(&context);
    let text = "A long workspace path /Users/example/projects/with/a/very/long/folder/name that should wrap instead of escaping the window";
    let (rect, _) = frame(&context, 0., vec![], text);
    let position = rect.center();
    let (_, before) = frame(
        &context,
        0.1,
        vec![egui::Event::PointerMoved(position)],
        text,
    );
    assert!(!has_text(&before, text));
    frame(&context, 0.4, vec![], text);
    frame(&context, 0.7, vec![], text);
    let (after_rect, output) = frame(&context, 0.8, vec![], text);
    assert_eq!(rect, after_rect, "tooltips must not change the page layout");
    let rendered = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(rendered) if rendered.galley.job.text == text => Some(rendered),
            _ => None,
        })
        .expect("tooltip appears after the hover delay");
    assert!(rendered.galley.rows.len() > 1);
    assert_eq!(
        rendered.galley.job.sections[0].format.font_id.size,
        theme::TOOLTIP_FONT_SIZE
    );
    let bounds = context
        .memory(|memory| {
            memory
                .areas()
                .visible_layer_ids()
                .into_iter()
                .filter(|layer| layer.order == egui::Order::Tooltip)
                .find_map(|layer| memory.area_rect(layer.id))
        })
        .expect("tooltip bounds");
    assert!(context.screen_rect().contains_rect(bounds), "{bounds:?}");
    let has_surface = |shape: &egui::Shape| {
        matches!(shape,
            egui::Shape::Rect(rect) if rect.fill == Color32::WHITE
                && rect.stroke == theme::floating_frame(&context).stroke
                && rect.corner_radius == theme::floating_frame(&context).corner_radius
        )
    };
    assert!(output.shapes.iter().any(|shape| match &shape.shape {
        egui::Shape::Vec(shapes) => shapes.iter().any(has_surface),
        shape => has_surface(shape),
    }));
    let (_, gone) = frame(
        &context,
        0.9,
        vec![egui::Event::PointerMoved(egui::pos2(320., 20.))],
        text,
    );
    assert!(!has_text(&gone, text));
}

#[test]
fn empty_hints_and_open_menus_do_not_show_a_tooltip() {
    for text in ["  ", "Open the workspace"] {
        let context = egui::Context::default();
        theme::apply(&context);
        let (rect, _) = frame(&context, 0., vec![], text);
        if !text.trim().is_empty() {
            context.memory_mut(|memory| memory.open_popup(egui::Id::new("other-menu")));
        }
        frame(
            &context,
            0.1,
            vec![egui::Event::PointerMoved(rect.center())],
            text,
        );
        frame(&context, 0.8, vec![], text);
        let (_, output) = frame(&context, 0.9, vec![], text);
        assert!(!has_text(&output, text));
    }
}
