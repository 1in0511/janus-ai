use super::*;
use std::cell::Cell;

fn frame(
    context: &egui::Context,
    top: f32,
    events: Vec<egui::Event>,
    mut render: impl FnMut(&mut egui::Ui),
) -> egui::FullOutput {
    theme::apply(context);
    context.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(660., 608.),
            )),
            events,
            ..Default::default()
        },
        |context| {
            egui::CentralPanel::default().show(context, |ui| {
                ui.add_space(top);
                render(ui);
            });
        },
    )
}

fn text_centers(output: &egui::FullOutput, label: &str) -> Vec<egui::Pos2> {
    output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == label => {
                Some(text.pos + text.galley.size() / 2.)
            }
            _ => None,
        })
        .collect()
}

fn click(position: egui::Pos2) -> Vec<egui::Event> {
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
    ]
}

#[test]
fn opening_loads_options_lazily_and_duplicate_labels_select_by_index() {
    let context = egui::Context::default();
    let loads = Cell::new(0);
    let mut action = DropdownAction::default();
    let mut render = |ui: &mut egui::Ui| {
        action = Dropdown::new("choice").show(ui, &"Choose", Some(0), |_| {
            loads.set(loads.get() + 1);
            vec!["Same name", "Same name"]
        });
    };
    let output = frame(&context, 200., vec![], &mut render);
    assert_eq!(loads.get(), 0);
    let trigger = text_centers(&output, "Choose")[0];
    frame(&context, 200., click(trigger), &mut render);
    assert!(action.opened);
    assert_eq!(loads.get(), 1);

    let mut render = |ui: &mut egui::Ui| {
        action = Dropdown::new("choice")
            .show(ui, &"Choose", Some(0), |_| vec!["Same name", "Same name"]);
    };
    let output = frame(&context, 200., vec![], &mut render);
    let rows = text_centers(&output, "Same name");
    assert_eq!(rows.len(), 2);
    frame(&context, 200., click(rows[1]), &mut render);
    assert_eq!(action.selected, Some(1));
    assert!(!context.memory(|memory| memory.any_popup_open()));
}

#[test]
fn popup_opens_down_by_default_and_flips_when_the_bottom_has_no_room() {
    for (top, above) in [(250., false), (0., false), (550., true)] {
        let context = egui::Context::default();
        frame(&context, top, vec![], |ui| {
            Dropdown::new("direction")
                .force_open(true)
                .show(ui, &"Choose", None, |_| vec!["Option"]);
        });
        let output = frame(&context, top, vec![], |ui| {
            Dropdown::new("direction").show(ui, &"Choose", None, |_| vec!["Option"]);
        });
        let trigger = text_centers(&output, "Choose")[0];
        let option = text_centers(&output, "Option")[0];
        if above {
            assert!(option.y < trigger.y - MENU_GAP);
        } else {
            assert!(option.y > trigger.y + MENU_GAP);
        }
    }
}

#[test]
fn explicit_upward_popup_keeps_the_model_menu_behavior_and_top_edge_fallback() {
    for (top, above) in [(250., true), (0., false)] {
        let context = egui::Context::default();
        for open in [true, false] {
            let output = frame(&context, top, vec![], |ui| {
                Dropdown::new("upward")
                    .direction(egui::AboveOrBelow::Above)
                    .force_open(open)
                    .show(ui, &"Choose", None, |_| vec!["Option"]);
            });
            if !open {
                let trigger = text_centers(&output, "Choose")[0];
                let option = text_centers(&output, "Option")[0];
                if above {
                    assert!(option.y < trigger.y - MENU_GAP);
                } else {
                    assert!(option.y > trigger.y + MENU_GAP);
                }
            }
        }
    }
}

#[test]
fn escape_and_outside_click_close_without_selecting() {
    for events in [
        vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        click(egui::pos2(600., 550.)),
    ] {
        let context = egui::Context::default();
        frame(&context, 200., vec![], |ui| {
            Dropdown::new("dismiss")
                .force_open(true)
                .show(ui, &"Choose", None, |_| vec!["Option"]);
        });
        frame(&context, 200., vec![], |ui| {
            Dropdown::new("dismiss").show(ui, &"Choose", None, |_| vec!["Option"]);
        });
        let mut selected = None;
        frame(&context, 200., events, |ui| {
            selected = Dropdown::new("dismiss")
                .show(ui, &"Choose", None, |_| vec!["Option"])
                .selected;
        });
        assert_eq!(selected, None);
        assert!(!context.memory(|memory| memory.any_popup_open()));
    }
}
