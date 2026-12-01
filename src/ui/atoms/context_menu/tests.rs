use super::*;
use crate::ui::atoms::TooltipExt;

struct Output {
    triggers: Vec<egui::Rect>,
    selected: Option<(usize, usize)>,
    frame: egui::FullOutput,
}

fn frame(context: &egui::Context, events: Vec<egui::Event>, enabled: bool) -> Output {
    let mut output = Output {
        triggers: Vec::new(),
        selected: None,
        frame: egui::FullOutput::default(),
    };
    output.frame = context.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(360., 240.),
            )),
            events,
            ..Default::default()
        },
        |context| {
            egui::CentralPanel::default().show(context, |ui| {
                ui.add_space(160.);
                ui.horizontal(|ui| {
                    for index in 0..2 {
                        if index == 1 {
                            ui.add_space(220.);
                        }
                        let response = ui.button(format!("Chat {index}"));
                        output.triggers.push(response.rect);
                        if let Some(item) = context_menu(
                            ui,
                            &response,
                            &[
                                MenuItem::new("Rename", Icon::Edit),
                                MenuItem::new("Delete", Icon::Trash)
                                    .destructive()
                                    .enabled(enabled),
                            ],
                        ) {
                            output.selected = Some((index, item));
                        }
                        response.tooltip("Context menu trigger");
                    }
                });
            });
        },
    );
    output
}

fn click(position: egui::Pos2, button: egui::PointerButton) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(position),
        egui::Event::PointerButton {
            pos: position,
            button,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        },
        egui::Event::PointerButton {
            pos: position,
            button,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        },
    ]
}

fn item_position(output: &Output, label: &str) -> egui::Pos2 {
    output
        .frame
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == label => {
                Some(text.pos + text.galley.size() / 2.)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing menu item {label}"))
}

fn open(context: &egui::Context, enabled: bool) -> Output {
    theme::apply(context);
    egui_extras::install_image_loaders(context);
    let initial = frame(context, vec![], enabled);
    frame(
        context,
        click(initial.triggers[0].center(), egui::PointerButton::Secondary),
        enabled,
    );
    frame(context, vec![], enabled)
}

#[test]
fn right_click_menu_fits_the_window_and_dispatches_then_closes() {
    let context = egui::Context::default();
    let output = open(&context, true);
    assert!(context.memory(|memory| memory.any_popup_open()));
    let rect = context
        .memory(|memory| {
            memory
                .areas()
                .visible_layer_ids()
                .into_iter()
                .filter(|layer| layer.order == egui::Order::Foreground)
                .find_map(|layer| memory.area_rect(layer.id))
        })
        .expect("menu bounds");
    assert!(context.screen_rect().contains_rect(rect), "{rect:?}");
    assert!(
        rect.width() < 190. && rect.height() < 85.,
        "compact menu: {rect:?}"
    );
    let output = frame(
        &context,
        click(
            item_position(&output, "Delete"),
            egui::PointerButton::Primary,
        ),
        true,
    );
    assert_eq!(output.selected, Some((0, 1)));
    assert!(!context.memory(|memory| memory.any_popup_open()));
}

#[test]
fn disabled_actions_do_nothing_and_clicking_outside_or_escape_closes() {
    let context = egui::Context::default();
    let output = open(&context, false);
    let output = frame(
        &context,
        click(
            item_position(&output, "Delete"),
            egui::PointerButton::Primary,
        ),
        false,
    );
    assert_eq!(output.selected, None);
    assert!(context.memory(|memory| memory.any_popup_open()));
    frame(
        &context,
        click(egui::pos2(20., 20.), egui::PointerButton::Primary),
        false,
    );
    assert!(!context.memory(|memory| memory.any_popup_open()));
    open(&context, true);
    frame(
        &context,
        vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        true,
    );
    assert!(!context.memory(|memory| memory.any_popup_open()));
}

#[test]
fn right_clicking_another_trigger_retargets_the_single_open_menu() {
    let context = egui::Context::default();
    let initial = open(&context, true);
    frame(
        &context,
        click(initial.triggers[1].center(), egui::PointerButton::Secondary),
        true,
    );
    let output = frame(&context, vec![], true);
    let output = frame(
        &context,
        click(
            item_position(&output, "Rename"),
            egui::PointerButton::Primary,
        ),
        true,
    );
    assert_eq!(output.selected, Some((1, 0)));
    assert!(!context.memory(|memory| memory.any_popup_open()));
}
