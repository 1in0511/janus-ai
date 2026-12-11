use super::*;
use crate::{
    domain::{
        attachment::Attachment,
        execution::{Step, StepKind, StepStatus},
        plan::{PlanStatus, PlanStep, TaskPlan},
        settings::Expansion,
    },
    ui::{atoms, components},
};

fn frame(context: &egui::Context) -> egui::FullOutput {
    let mut thought = Step::new("thinking".into(), StepKind::Model, "Model".into());
    thought.thinking = "Reasoning sample".into();
    thought.finish(StepStatus::Completed, "done");
    let mut command = Step::new("command".into(), StepKind::Tool, "Run · cargo check".into());
    command.arguments = serde_json::json!({"command":"cargo check"}).to_string();
    command.output = serde_json::json!({"stdout":"Progress sample", "running":true}).to_string();
    let plan = TaskPlan {
        explanation: "Plan explanation".into(),
        plan: vec![
            PlanStep {
                step: "Completed task".into(),
                status: PlanStatus::Completed,
            },
            PlanStep {
                step: "Current task".into(),
                status: PlanStatus::InProgress,
            },
            PlanStep {
                step: "Pending task".into(),
                status: PlanStatus::Pending,
            },
        ],
    };
    context.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900., 1400.),
            )),
            time: Some(context.input(|input| input.time) + 0.1),
            ..Default::default()
        },
        |context| {
            egui::CentralPanel::default().show(context, |ui| {
                components::attachments::show(
                    ui,
                    &[Attachment {
                        id: "theme-test".into(),
                        name: "sample.rs".into(),
                        media_type: "text/plain".into(),
                        byte_len: 10,
                        ..Default::default()
                    }],
                    false,
                );
                atoms::file_chip(ui, ui.id().with("file-chip"), "changes.rs", 3, 1, false);
                components::task_plan::show(ui, &plan, true);
                components::execution_log::show(
                    ui,
                    1,
                    &[thought.clone(), command.clone()],
                    &mut None,
                );
                atoms::slider(ui, "Slider sample", &mut 0.5, 0. ..=1., 0.1);
                atoms::energy_slider(ui, &mut 2., 4);
                atoms::progress_ring(ui, Some(0.5), palette(ui.ctx()).muted, egui::Sense::click());
                atoms::tag(ui, "Tag sample", false);
                components::message_editor::show(
                    ui,
                    &mut components::message_editor::MessageEdit {
                        chat: 1,
                        position: 1,
                        content: "Edit sample".into(),
                        focus: false,
                    },
                    &[],
                    false,
                    false,
                );
            });
        },
    )
}

fn settled(context: &egui::Context) -> egui::FullOutput {
    let mut output = frame(context);
    for _ in 0..12 {
        output = frame(context);
    }
    output
}

fn text_color(output: &egui::FullOutput, label: &str) -> Color32 {
    output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == label => {
                Some(text.galley.job.sections[0].format.color)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing rendered text: {label}"))
}

#[test]
fn switching_themes_recolors_existing_cards_trace_plan_controls_and_editor_without_recreation() {
    let context = egui::Context::default();
    egui_extras::install_image_loaders(&context);
    apply(&context);
    let mut settings = paper();
    settings.preferences.thinking = Expansion::Expanded;
    apply_preferences(&context, settings.preferences);
    let original = settled(&context);
    apply_extension(&context, &settings);
    let colors = palette(&context);
    let themed = settled(&context);
    for (label, shade) in [
        ("sample.rs", 80),
        ("Completed task", 145),
        ("Pending task", 120),
        ("Plan explanation", 130),
        ("Reasoning sample", 110),
        ("Progress sample", 110),
        ("cargo check", 110),
    ] {
        assert_eq!(text_color(&themed, label), colors.neutral(shade), "{label}");
    }
    assert_eq!(text_color(&themed, "重新生成"), colors.on_accent());
    assert!(
        themed
            .shapes
            .iter()
            .filter(|shape| matches!(&shape.shape,
                egui::Shape::Rect(rect) if rect.fill == colors.main
            ))
            .count()
            >= 2,
        "attachment and file chips must use themed fills"
    );
    assert!(
        themed
            .shapes
            .iter()
            .filter(|shape| matches!(&shape.shape,
                egui::Shape::Rect(rect) if rect.stroke.color == colors.neutral(233)
            ))
            .count()
            >= 2,
        "attachment and file chips must use themed borders"
    );
    for fill in [
        colors.neutral(236),
        colors.neutral(229),
        colors.accent,
        colors.neutral(247),
    ] {
        assert!(
            themed.shapes.iter().any(|shape| matches!(&shape.shape,
                egui::Shape::Rect(rect) if rect.fill == fill
            )),
            "missing themed control surface {fill:?}"
        );
    }
    settings.theme.clear();
    apply_extension(&context, &settings);
    let restored = settled(&context);
    for label in [
        "sample.rs",
        "Completed task",
        "Pending task",
        "Reasoning sample",
        "Progress sample",
        "重新生成",
    ] {
        assert_eq!(
            text_color(&restored, label),
            text_color(&original, label),
            "{label} must restore"
        );
    }
}
