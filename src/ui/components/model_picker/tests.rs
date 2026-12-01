use super::*;
use crate::ui::{
    atoms::dropdown::{MENU_GAP, MENU_HEIGHT},
    theme,
};

fn frame(
    context: &egui::Context,
    open: bool,
    events: Vec<egui::Event>,
    models: &[String],
) -> (Action, egui::FullOutput) {
    theme::apply(context);
    egui_extras::install_image_loaders(context);
    let mut action = Action::default();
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
                ui.add_space(450.);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    action = show(
                        ui,
                        ModelList {
                            selected: models.first().map(String::as_str).unwrap_or_default(),
                            models,
                            loading: false,
                            error: None,
                        },
                        open,
                        &crate::domain::Settings::default(),
                    );
                });
            });
        },
    );
    (action, output)
}

#[test]
fn selecting_a_model_closes_the_compact_dropdown() {
    let context = egui::Context::default();
    let models = ["alpha".into(), "beta".into()];
    frame(&context, true, vec![], &models);
    let (_, output) = frame(&context, false, vec![], &models);
    let trigger_position = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == "alpha" => Some(text.pos),
            _ => None,
        })
        .expect("model selector trigger");
    let position = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == "beta" => {
                Some(text.pos + text.galley.size() / 2.)
            }
            _ => None,
        })
        .expect("model choices in the dropdown");
    assert!(position.y < trigger_position.y - MENU_GAP);
    let (selected, _) = frame(
        &context,
        false,
        vec![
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
        ],
        &models,
    );
    assert_eq!(selected.selected.as_deref(), Some("beta"));
    assert!(!context.memory(|memory| memory.any_popup_open()));
}

#[test]
fn menu_fits_short_lists_and_caps_long_lists() {
    let mut heights = Vec::new();
    for count in [0, 1, 2, 8] {
        let context = egui::Context::default();
        let models: Vec<_> = (0..count).map(|index| format!("model-{index}")).collect();
        frame(&context, true, vec![], &models);
        frame(&context, false, vec![], &models);
        let rect = context
            .memory(|memory| {
                memory
                    .areas()
                    .visible_layer_ids()
                    .into_iter()
                    .filter(|layer| layer.order == egui::Order::Foreground)
                    .find_map(|layer| memory.area_rect(layer.id))
            })
            .expect("model menu surface");
        let margin = egui::Frame::popup(&context.style()).total_margin().sum().y;
        assert!(
            rect.height() <= MENU_HEIGHT + margin + 1.,
            "{count} models: {rect:?}"
        );
        heights.push(rect.height());
    }
    assert!(heights[0] < 60. && heights[1] < 60., "{heights:?}");
    assert!(heights[2] > heights[1] && heights[2] < 100., "{heights:?}");
    assert!(heights[3] > heights[2], "{heights:?}");
}
