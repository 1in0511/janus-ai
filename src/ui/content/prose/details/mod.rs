mod parser;
use super::{
    Renderer,
    inline::InlineStyle,
    tree::{self, Node},
};
use crate::ui::atoms;
use eframe::egui::{self, Frame, Margin};
#[cfg(test)]
pub(super) use parser::latex_delimiters;
pub(super) use parser::parse;

pub(super) struct Details {
    pub summary: Vec<Node<'static>>,
    pub open: bool,
}

pub(super) fn show(
    ui: &mut egui::Ui,
    renderer: &mut Renderer<'_>,
    node: &Node<'_>,
    details: &Details,
    style: InlineStyle<'_>,
) {
    let id = ui.id().with("html-details");
    let mut open = ui.data_mut(|data| *data.get_temp_mut_or_insert_with(id, || details.open));
    let title = tree::text(&details.summary);
    let title = if title.trim().is_empty() {
        t!("详细信息", "Details")
    } else {
        title.trim()
    };
    let openness = atoms::openness(ui, id, open);
    if atoms::tool_group_header(ui, title, open, openness).clicked() {
        open = !open;
        ui.data_mut(|data| data.insert_temp(id, open));
        ui.ctx().request_repaint();
    }
    atoms::animated_body(ui, id, openness, open, |ui| {
        Frame::NONE
            .inner_margin(Margin {
                left: 18,
                right: 0,
                top: 4,
                bottom: 4,
            })
            .show(ui, |ui| {
                renderer.sequence(ui, &node.children, style);
            });
    });
}
