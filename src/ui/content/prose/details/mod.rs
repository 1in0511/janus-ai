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
    // A closed section holding what the find bar looks for opens while it looks, so the
    // match it counts can be seen; closed again by hand, it stays closed for that search.
    let closed_for = id.with("closed-during-find");
    let mut found = crate::ui::content::find::held_in(ui.ctx(), || tree::text(&node.children))
        .filter(|needle| {
            ui.data(|data| data.get_temp::<std::sync::Arc<str>>(closed_for))
                .as_deref()
                != Some(&**needle)
        });
    let shown = open || found.is_some();
    let openness = atoms::openness(ui, id, shown);
    if atoms::tool_group_header(ui, title, shown, openness).clicked() {
        if let Some(needle) = found.take().filter(|_| shown) {
            ui.data_mut(|data| data.insert_temp(closed_for, needle));
        }
        open = !shown;
        ui.data_mut(|data| data.insert_temp(id, open));
        ui.ctx().request_repaint();
    }
    atoms::animated_body(ui, id, openness, open || found.is_some(), |ui| {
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
