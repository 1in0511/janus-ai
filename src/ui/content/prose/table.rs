use super::{
    inline::{InlineStyle, inline, natural_width},
    tree::Node,
};
use crate::ui::theme::{self, BUTTON_CORNER_RADIUS};
use eframe::egui::{self, Align, CornerRadius, Layout, Rect, Shape, Stroke};
use pulldown_cmark::{Alignment, Event, Tag};

const CELL_PADDING: egui::Vec2 = egui::vec2(12., 9.);
/// The narrowest a column whose text wraps is made; a table wider than the reply
/// scrolls sideways.
const MIN_COLUMN_WIDTH: f32 = 120.;
/// The narrowest any column is, as one holding a single digit.
const MIN_CELL_WIDTH: f32 = 40.;
/// Room beyond a cell's text on one line, so it does not wrap for a rounding, or for the
/// room streamed text keeps for its cursor.
const CELL_SLACK: f32 = 8.;

fn alignment(alignment: Option<&Alignment>) -> Align {
    match alignment {
        Some(Alignment::Center) => Align::Center,
        Some(Alignment::Right) => Align::Max,
        _ => Align::Min,
    }
}

fn cell_style(header: bool, align: Align, style: InlineStyle<'_>) -> InlineStyle<'_> {
    InlineStyle {
        strong: header || style.strong,
        align: Some(align),
        ..style
    }
}

/// Each column as wide as its widest cell on one line.
fn natural_widths(
    ui: &egui::Ui,
    rows: &[&Node<'_>],
    alignments: &[Alignment],
    style: InlineStyle<'_>,
) -> Vec<f32> {
    let columns = alignments.len().max(1);
    let mut widths = vec![MIN_CELL_WIDTH; columns];
    for row in rows {
        let header = matches!(row.event, Event::Start(Tag::TableHead));
        for (column, cell) in row.children.iter().take(columns).enumerate() {
            let style = cell_style(header, alignment(alignments.get(column)), style);
            let text = natural_width(ui, &cell.children.iter().collect::<Vec<_>>(), style);
            widths[column] = widths[column].max(text + CELL_PADDING.x * 2. + CELL_SLACK);
        }
    }
    widths
}

/// Column widths within `available` for columns `natural` wide: as GitHub and chat
/// pages lay tables out, a column whose text fits a fair share of the room keeps its
/// width, and the others share what is left, no narrower than `MIN_COLUMN_WIDTH`.
fn fit(natural: &[f32], available: f32) -> Vec<f32> {
    let mut widths = natural.to_vec();
    if natural.iter().sum::<f32>() <= available {
        return widths;
    }
    let mut open: Vec<usize> = (0..natural.len()).collect();
    let mut remaining = available;
    loop {
        let share = remaining / open.len() as f32;
        let (fits, rest): (Vec<usize>, Vec<usize>) =
            open.iter().partition(|&&column| natural[column] <= share);
        if fits.is_empty() || rest.is_empty() {
            for column in rest {
                widths[column] = share.max(MIN_COLUMN_WIDTH);
            }
            return widths;
        }
        remaining -= fits.iter().map(|&column| natural[column]).sum::<f32>();
        open = rest;
    }
}

fn row(
    ui: &mut egui::Ui,
    node: &Node<'_>,
    alignments: &[Alignment],
    widths: &[f32],
    style: InlineStyle<'_>,
    index: usize,
    last: bool,
) {
    let columns = alignments.len().max(1);
    let width: f32 = widths.iter().sum();
    let origin = ui.next_widget_position();
    let header = matches!(node.event, Event::Start(Tag::TableHead));
    let background = ui.painter().add(Shape::Noop);
    let mut height: f32 = 0.;
    let mut left = 0.;
    for (column, cell) in node.children.iter().take(columns).enumerate() {
        let align = alignment(alignments.get(column));
        let column_width = widths[column];
        let content_rect = Rect::from_min_size(
            origin + egui::vec2(left, 0.) + CELL_PADDING,
            egui::vec2(column_width - CELL_PADDING.x * 2., f32::INFINITY),
        );
        left += column_width;
        let mut cell_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt((index, column))
                .max_rect(content_rect)
                .layout(Layout::top_down(align)),
        );
        inline(
            &mut cell_ui,
            &cell.children.iter().collect::<Vec<_>>(),
            cell_style(header, align, style),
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
        let rows: Vec<_> = node
            .children
            .iter()
            .filter(|node| matches!(node.event, Event::Start(Tag::TableHead | Tag::TableRow)))
            .collect();
        let widths = fit(
            &natural_widths(ui, &rows, alignments, style),
            viewport_width,
        );
        let width: f32 = widths.iter().sum();
        egui::ScrollArea::horizontal()
            .max_width(viewport_width)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 0.;
                let background = ui.painter().add(Shape::Noop);
                let origin = ui.next_widget_position();
                for (index, node) in rows.iter().enumerate() {
                    row(
                        ui,
                        node,
                        alignments,
                        &widths,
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
