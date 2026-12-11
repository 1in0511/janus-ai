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

#[test]
fn a_long_list_narrows_as_you_type_and_enter_picks_the_first_match() {
    let context = egui::Context::default();
    let options: Vec<String> = (0..12)
        .map(|index| format!("model-{index}"))
        .chain(["GPT-Special".to_owned()])
        .collect();
    let show = |events: Vec<egui::Event>, force: bool| {
        let mut selected = None;
        let output = frame(&context, 20., events, |ui| {
            selected = Dropdown::new("models")
                .searchable("Search models")
                .force_open(force)
                .show(ui, &"Choose", None, |_| {
                    options.iter().map(String::as_str).collect()
                })
                .selected;
        });
        (output, selected)
    };
    show(vec![], true);
    let (_, selected) = show(vec![egui::Event::Text("spec".into())], false);
    assert!(selected.is_none());
    let (output, _) = show(vec![], false);
    assert!(text_centers(&output, "model-3").is_empty());
    assert_eq!(text_centers(&output, "GPT-Special").len(), 1);
    let (_, selected) = show(
        vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        false,
    );
    assert_eq!(selected, Some(12));
    assert!(!context.memory(|memory| memory.any_popup_open()));

    // Opened again, the list starts whole; nothing matching says so.
    show(vec![], true);
    let (output, _) = show(vec![], false);
    assert_eq!(text_centers(&output, "model-0").len(), 1);
    show(vec![egui::Event::Text("zzz".into())], false);
    let (output, _) = show(vec![], false);
    assert_eq!(text_centers(&output, "没有匹配项").len(), 1);
}

#[test]
fn a_short_list_has_no_search_field() {
    let context = egui::Context::default();
    let render = |ui: &mut egui::Ui| {
        Dropdown::new("short")
            .searchable("Search models")
            .force_open(true)
            .show(ui, &"Choose", None, |_| vec!["One", "Two"]);
    };
    frame(&context, 20., vec![], render);
    let output = frame(&context, 20., vec![], render);
    assert_eq!(text_centers(&output, "Two").len(), 1);
    assert!(text_centers(&output, "Search models").is_empty());
}

#[test]
fn a_long_list_opens_on_the_current_choice() {
    let context = egui::Context::default();
    let options: Vec<String> = (0..40).map(|index| format!("model-{index}")).collect();
    let render = |ui: &mut egui::Ui| {
        Dropdown::new("long")
            .force_open(true)
            .show(ui, &"model-30", Some(30), |_| {
                options.iter().map(String::as_str).collect()
            });
    };
    let visible = |output: &egui::FullOutput, label: &str| {
        output.shapes.iter().any(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == label => {
                shape.clip_rect.contains(text.pos + text.galley.size() / 2.)
            }
            _ => false,
        })
    };
    frame(&context, 20., vec![], render);
    let mut output = frame(&context, 20., vec![], render);
    for _ in 0..30 {
        output = frame(&context, 20., vec![], render);
    }
    assert!(visible(&output, "model-30"));
    assert!(!visible(&output, "model-0"));
}
