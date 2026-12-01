use super::{
    inline::{InlineStyle, inline},
    tree::Node,
};
use crate::ui::theme::{self, BUTTON_CORNER_RADIUS};
use eframe::egui::{self, Align, CornerRadius, Layout, Rect, Shape, Stroke};
use pulldown_cmark::{Alignment, Event, Tag};

const CELL_PADDING: egui::Vec2 = egui::vec2(12., 9.);
const MIN_COLUMN_WIDTH: f32 = 120.;

fn alignment(alignment: Option<&Alignment>) -> Align {
    match alignment {
        Some(Alignment::Center) => Align::Center,
        Some(Alignment::Right) => Align::Max,
        _ => Align::Min,
    }
}

fn row(
    ui: &mut egui::Ui,
    node: &Node<'_>,
    alignments: &[Alignment],
    width: f32,
    style: InlineStyle<'_>,
    index: usize,
    last: bool,
) {
    let columns = alignments.len().max(1);
    let column_width = width / columns as f32;
    let origin = ui.next_widget_position();
    let header = matches!(node.event, Event::Start(Tag::TableHead));
    let background = ui.painter().add(Shape::Noop);
    let mut height: f32 = 0.;
    for (column, cell) in node.children.iter().take(columns).enumerate() {
        let align = alignment(alignments.get(column));
        let content_rect = Rect::from_min_size(
            origin + egui::vec2(column as f32 * column_width, 0.) + CELL_PADDING,
            egui::vec2(column_width - CELL_PADDING.x * 2., f32::INFINITY),
        );
        let mut cell_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt((index, column))
                .max_rect(content_rect)
                .layout(Layout::top_down(align)),
        );
        inline(
            &mut cell_ui,
            &cell.children.iter().collect::<Vec<_>>(),
            InlineStyle {
                strong: header || style.strong,
                align: Some(align),
                ..style
            },
        );
        height = height.max(cell_ui.min_rect().height());
    }
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(width, height.max(18.) + CELL_PADDING.y * 2.),
        egui::Sense::hover(),
    );
    if header {
        ui.painter().set(
            background,
            Shape::rect_filled(
                rect,
                CornerRadius {
                    nw: BUTTON_CORNER_RADIUS,
                    ne: BUTTON_CORNER_RADIUS,
                    sw: if last { BUTTON_CORNER_RADIUS } else { 0 },
                    se: if last { BUTTON_CORNER_RADIUS } else { 0 },
                },
                theme::palette(ui.ctx()).sidebar,
            ),
        );
    }
    if !last {
        ui.painter().hline(
            rect.x_range(),
            rect.bottom(),
            Stroke::new(
                ui.ctx().pixels_per_point().recip(),
                theme::palette(ui.ctx()).border,
            ),
        );
    }
}

pub(super) fn show(
    ui: &mut egui::Ui,
    node: &Node<'_>,
    alignments: &[Alignment],
    style: InlineStyle<'_>,
) {
    let response = ui.push_id(("markdown-table", node.offset), |ui| {
        let viewport_width = ui.available_width();
        let width = viewport_width.max(alignments.len() as f32 * MIN_COLUMN_WIDTH);
        egui::ScrollArea::horizontal()
            .max_width(viewport_width)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 0.;
                let background = ui.painter().add(Shape::Noop);
                let origin = ui.next_widget_position();
                let rows: Vec<_> = node
                    .children
                    .iter()
                    .filter(|node| {
                        matches!(node.event, Event::Start(Tag::TableHead | Tag::TableRow))
                    })
                    .collect();
                for (index, node) in rows.iter().enumerate() {
                    row(
                        ui,
                        node,
                        alignments,
                        width,
                        style,
                        index,
                        index + 1 == rows.len(),
                    );
                }
                let rect = Rect::from_min_max(origin, ui.min_rect().right_bottom());
                ui.painter().set(
                    background,
                    Shape::rect_filled(rect, BUTTON_CORNER_RADIUS, theme::palette(ui.ctx()).main),
                );
                ui.painter().rect_stroke(
                    rect,
                    BUTTON_CORNER_RADIUS,
                    Stroke::new(
                        ui.ctx().pixels_per_point().recip(),
                        theme::palette(ui.ctx()).border,
                    ),
                    egui::StrokeKind::Inside,
                );
            });
    });
    if let Some(stream) = style.stream {
        stream.block_tail(response.response.rect);
    }
}
