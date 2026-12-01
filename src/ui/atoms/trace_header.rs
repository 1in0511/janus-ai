use crate::ui::theme::{self, trace_font_size};
use eframe::egui::{self, Color32, FontId, Response, Shape, Stroke};
use std::{sync::Arc, time::Duration};

fn sparkle(ui: &egui::Ui, center: egui::Pos2, color: Color32) {
    let points = [
        (0., -6.7),
        (1.6, -1.9),
        (6.7, 0.),
        (1.6, 1.9),
        (0., 6.7),
        (-1.6, 1.9),
        (-6.7, 0.),
        (-1.6, -1.9),
    ];
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(center, color);
    for (x, y) in points {
        mesh.colored_vertex(center + egui::vec2(x, y), color);
    }
    for index in 0..8 {
        mesh.add_triangle(0, index + 1, (index + 1) % 8 + 1);
    }
    ui.painter().add(Shape::mesh(mesh));
}

pub(crate) fn trace_header(
    ui: &mut egui::Ui,
    label: &str,
    working: bool,
    expanded: bool,
    openness: f32,
    text_opacity: f32,
) -> Response {
    let colors = theme::palette(ui.ctx());
    let color = colors.neutral(110);
    let font = FontId::proportional(trace_font_size(ui.ctx()));
    let available = ui.available_width();
    let mut job = egui::text::LayoutJob::simple_singleline(label.into(), font, color);
    job.wrap.max_width = (available - 46.).max(0.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.fonts(|fonts| fonts.layout_job(job));
    let width = (galley.size().x + 46.).min(available);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 26.), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::CollapsingHeader,
            ui.is_enabled(),
            expanded,
            label,
        )
    });
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(
            rect.expand2(egui::vec2(6., 0.)),
            f32::from(colors.radius),
            ui.visuals().widgets.hovered.weak_bg_fill,
        );
    }
    let active = ui.ctx().animate_value_with_time(
        response.id.with("working"),
        if working { 1. } else { 0. },
        0.2,
    );
    sparkle(
        ui,
        rect.left_center() + egui::vec2(8., 0.),
        colors.neutral((160. - active * 50.) as u8),
    );
    let mut galley = (*galley).clone();
    if working {
        let time = ui.input(|input| input.time) as f32;
        let highlight = (time / 1.4).fract() * 2. - 0.5;
        let text_width = galley.size().x.max(1.);
        for row in &mut galley.rows {
            for vertex in &mut row.visuals.mesh.vertices {
                let x = vertex.pos.x / text_width;
                let intensity = (1. - ((x - highlight) / 0.3).abs()).clamp(0., 1.);
                vertex.color = colors.neutral((155. - intensity * 90.) as u8);
            }
        }
        ui.ctx().request_repaint_after(Duration::from_millis(16));
    } else {
        for row in &mut galley.rows {
            for vertex in &mut row.visuals.mesh.vertices {
                vertex.color = vertex.color.gamma_multiply(text_opacity);
            }
        }
    }
    let position = rect.left_center() + egui::vec2(24., -galley.size().y / 2.);
    ui.painter().galley(position, Arc::new(galley), color);
    let center = rect.right_center() - egui::vec2(6., 0.);
    let rotate = egui::emath::Rot2::from_angle(openness * std::f32::consts::PI);
    ui.painter().add(Shape::line(
        [
            egui::vec2(-3., -1.5),
            egui::vec2(0., 1.5),
            egui::vec2(3., -1.5),
        ]
        .map(|point| center + rotate * point)
        .to_vec(),
        Stroke::new(1.3_f32, colors.neutral(160)),
    ));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}
