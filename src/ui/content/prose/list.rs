use super::{
    Renderer,
    inline::{InlineStyle, font_size, line_height},
    tree::Node,
};
use eframe::egui::{self, Align2, FontId, Stroke};
use pulldown_cmark::{Event, Tag};

fn task(item: &Node<'_>) -> Option<bool> {
    let first = item.children.first()?;
    match &first.event {
        Event::TaskListMarker(checked) => Some(*checked),
        Event::Start(Tag::Paragraph) => first.children.iter().find_map(|node| {
            if let Event::TaskListMarker(checked) = node.event {
                Some(checked)
            } else {
                None
            }
        }),
        _ => None,
    }
}

pub(super) fn show(
    ui: &mut egui::Ui,
    renderer: &mut Renderer<'_>,
    node: &Node<'_>,
    start: Option<u64>,
    style: InlineStyle<'_>,
) {
    let font = FontId::proportional(font_size(ui));
    let marker_width = start
        .map(|start| {
            ui.painter()
                .layout_no_wrap(
                    format!("{}.", start + node.children.len().saturating_sub(1) as u64),
                    font.clone(),
                    ui.visuals().text_color(),
                )
                .size()
                .x
        })
        .unwrap_or(16.)
        .max(16.);
    for (index, item) in node.children.iter().enumerate() {
        ui.push_id(index, |ui| {
            ui.horizontal_top(|ui| {
                let (rect, _) = ui.allocate_exact_size(
                    egui::vec2(marker_width, line_height(ui)),
                    egui::Sense::hover(),
                );
                let checked = task(item);
                // A task in a numbered list keeps its number, with the box after it; in
                // a bulleted one the box takes the bullet's place.
                if start.is_some() || checked.is_none() {
                    let marker = start
                        .map(|start| format!("{}.", start + index as u64))
                        .unwrap_or_else(|| "•".into());
                    let colors = crate::ui::theme::palette(ui.ctx());
                    let color = if style.weak && colors.customized {
                        colors.muted
                    } else if style.weak {
                        ui.visuals().weak_text_color()
                    } else {
                        ui.visuals().text_color()
                    };
                    ui.painter().text(
                        rect.right_center(),
                        Align2::RIGHT_CENTER,
                        marker,
                        font.clone(),
                        color,
                    );
                }
                if let Some(checked) = checked {
                    let rect = if start.is_some() {
                        ui.allocate_exact_size(
                            egui::vec2(18., line_height(ui)),
                            egui::Sense::hover(),
                        )
                        .0
                    } else {
                        rect
                    };
                    checkbox(ui, rect, checked);
                }
                ui.vertical(|ui| renderer.sequence(ui, &item.children, style));
            });
        });
    }
}

/// The box of a task, ticked when it is done, centred in `rect`.
fn checkbox(ui: &egui::Ui, rect: egui::Rect, checked: bool) {
    let box_rect = egui::Rect::from_center_size(rect.center(), egui::vec2(13., 13.));
    let colors = crate::ui::theme::palette(ui.ctx());
    let color = if colors.customized {
        colors.muted
    } else {
        ui.visuals().weak_text_color()
    };
    ui.painter().rect_stroke(
        box_rect,
        3,
        Stroke::new(1.0_f32, color),
        egui::StrokeKind::Inside,
    );
    if checked {
        ui.painter().add(egui::Shape::line(
            vec![
                box_rect.min + egui::vec2(3., 6.5),
                box_rect.min + egui::vec2(5.5, 9.),
                box_rect.min + egui::vec2(10., 4.),
            ],
            Stroke::new(1.4_f32, color),
        ));
    }
}
