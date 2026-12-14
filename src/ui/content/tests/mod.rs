use super::{code_block::code, *};
use super::{
    code_block::diff::*,
    preview::{browser_page, preview_request},
};
use crate::domain::changes::FileChange;
use crate::ui::theme::CODE_FONT_SIZE;
use eframe::egui;

mod code_blocks;
mod components;
mod details;
mod html;
mod layout;
mod links;
mod math;
mod media;
mod parsing;
mod preview;
mod quotes;
mod robustness;
mod streaming;
mod tables;

fn frame(
    context: &egui::Context,
    text: &str,
    events: Vec<egui::Event>,
) -> (egui::FullOutput, Option<PreviewRequest>) {
    content_frame(context, events, |ui, request| message(ui, text, request))
}

fn content_frame(
    context: &egui::Context,
    events: Vec<egui::Event>,
    mut render: impl FnMut(&mut egui::Ui, &mut Option<PreviewRequest>),
) -> (egui::FullOutput, Option<PreviewRequest>) {
    context.enable_accesskit();
    let mut request = None;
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
            egui::CentralPanel::default().show(context, |ui| render(ui, &mut request));
        },
    );
    (output, request)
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

fn position(output: &egui::FullOutput, label: &str) -> egui::Pos2 {
    output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == label => {
                Some(text.pos + text.galley.size() / 2.)
            }
            _ => None,
        })
        .or_else(|| {
            output
                .platform_output
                .accesskit_update
                .as_ref()?
                .nodes
                .iter()
                .find_map(|(_, node)| {
                    if node.label() == Some(label) {
                        let bounds = node.bounds()?;
                        Some(egui::pos2(
                            ((bounds.x0 + bounds.x1) / 2.) as f32,
                            ((bounds.y0 + bounds.y1) / 2.) as f32,
                        ))
                    } else {
                        None
                    }
                })
        })
        .unwrap_or_else(|| panic!("missing control {label}"))
}
