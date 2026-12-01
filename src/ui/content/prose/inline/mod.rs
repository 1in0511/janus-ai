mod layout;
mod paint;

use super::{anchors::Document, tree::Node};
use crate::ui::theme;
use eframe::egui::{self, text::LayoutJob};
use layout::{append, append_text, tagged};
use paint::paint;
use pulldown_cmark::{Event, Tag};

pub(super) use paint::follow;

#[derive(Clone, Copy, Default)]
pub(super) struct InlineStyle<'a> {
    pub(super) strong: bool,
    pub(super) emphasis: bool,
    pub(super) strike: bool,
    pub(super) weak: bool,
    pub(super) code: bool,
    pub(super) link: Option<&'a str>,
    pub(super) align: Option<egui::Align>,
    pub(super) document: Option<&'a Document>,
    pub(super) stream: Option<super::super::streaming::Stream<'a>>,
}

pub(super) fn font_size(ui: &egui::Ui) -> f32 {
    ui.style()
        .override_font_id
        .as_ref()
        .map(|font| font.size)
        .unwrap_or_else(|| theme::font_size(ui.ctx()))
}

pub(super) fn line_height(ui: &egui::Ui) -> f32 {
    // Snapped to whole physical pixels. egui rasterises glyphs without hinting, so a
    // fractional line height puts every successive baseline on a sub-pixel offset and
    // each row gets resampled -- at the default 15 x 1.65 = 24.75 only one row in four
    // landed on an integer. The effect is strongest at 100% scaling, where one point
    // is one pixel, which is why it reads as blurry on Windows and not on a Retina Mac.
    // Rounding here rather than at the constant covers every font-size and spacing
    // combination the settings sliders can produce, not just the default pair.
    let points = font_size(ui) * theme::preferences(ui.ctx()).line_spacing;
    let scale = ui.ctx().pixels_per_point();
    (points * scale).round().max(1.) / scale
}

fn has_image(node: &Node<'_>) -> bool {
    matches!(node.event, Event::Start(Tag::Image { .. })) || node.children.iter().any(has_image)
}

pub(super) fn inline(ui: &mut egui::Ui, nodes: &[&Node<'_>], style: InlineStyle<'_>) {
    let mut pending = Vec::new();
    for node in nodes {
        if let Event::Start(Tag::Image { .. }) = &node.event {
            text(ui, &pending, style);
            pending.clear();
            super::media::image(ui, node, style);
        } else if let Event::Start(tag) = &node.event {
            if has_image(node) {
                text(ui, &pending, style);
                pending.clear();
                inline(
                    ui,
                    &node.children.iter().collect::<Vec<_>>(),
                    tagged(tag, style),
                );
            } else {
                pending.push(*node);
            }
        } else {
            pending.push(*node);
        }
    }
    text(ui, &pending, style);
}

fn text(ui: &mut egui::Ui, nodes: &[&Node<'_>], style: InlineStyle<'_>) {
    let mut job = LayoutJob::default();
    let mut links = Vec::new();
    let mut formulas = Vec::new();
    append(ui, nodes, style, &mut job, &mut links, &mut formulas);
    paint(ui, job, links, formulas, style);
}

pub(super) fn label(ui: &mut egui::Ui, value: &str, style: InlineStyle<'_>) {
    let mut job = LayoutJob::default();
    let mut links = Vec::new();
    append_text(ui, value, style, &mut job, &mut links);
    paint(ui, job, links, Vec::new(), style);
}
