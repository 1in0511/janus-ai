use crate::domain::attachment::Attachment;
use crate::ui::atoms::{self, Icon};
use eframe::egui::{self, Align, Layout, Rect, ScrollArea, scroll_area::ScrollBarVisibility};

mod card;
#[cfg(test)]
mod tests;

pub(super) fn natural_width(context: &egui::Context, count: usize) -> f32 {
    if count == 0 {
        0.
    } else {
        count as f32 * (card::size(context).x + 6.) - 6.
    }
}

/// Drafts and sent messages share the same attachment cards.
pub(crate) fn show(
    ui: &mut egui::Ui,
    attachments: &[Attachment],
    removable: bool,
) -> Option<usize> {
    if attachments.is_empty() {
        return None;
    }
    let available = ui.available_width().max(1.);
    let mut size = card::size(ui.ctx());
    let total_width = natural_width(ui.ctx(), attachments.len());
    let overflowing = total_width > available;
    let navigation_width = if overflowing { 28. } else { 0. };
    let width = available.min(total_width);
    let viewport_width = (width - navigation_width * 2.).max(1.);
    size.x = size.x.min(viewport_width);
    let content_width = attachments.len() as f32 * (size.x + 6.) - 6.;
    let max_offset = (content_width - viewport_width).max(0.);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, size.y), egui::Sense::hover());
    let mut strip = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("attachments")
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    );
    let viewport = Rect::from_min_size(
        rect.min + egui::vec2(navigation_width, 0.),
        egui::vec2(viewport_width, size.y),
    );
    let mut viewport_ui = strip.new_child(
        egui::UiBuilder::new()
            .id_salt("viewport")
            .max_rect(viewport)
            .layout(Layout::top_down(Align::Min)),
    );
    viewport_ui.set_clip_rect(viewport.intersect(ui.clip_rect()));
    let id = viewport_ui.make_persistent_id(egui::Id::new("attachment-strip"));
    let mut offset = egui::scroll_area::State::load(ui.ctx(), id)
        .map_or(0., |state| state.offset.x)
        .clamp(0., max_offset);
    let previous_count = strip.data_mut(|data| {
        let previous = data.get_temp::<usize>(id.with("count"));
        data.insert_temp(id.with("count"), attachments.len());
        previous
    });
    if previous_count.is_some_and(|count: usize| attachments.len() > count) {
        offset = max_offset;
    }
    if overflowing {
        if navigation(
            &mut strip,
            Rect::from_center_size(
                rect.left_center() + egui::vec2(12., 0.),
                egui::Vec2::splat(24.),
            ),
            Icon::ChevronLeft,
            t!("上一个附件", "Previous attachment"),
            offset > 0.5,
        ) {
            offset = (offset - size.x - 6.).max(0.);
        }
        if navigation(
            &mut strip,
            Rect::from_center_size(
                rect.right_center() - egui::vec2(12., 0.),
                egui::Vec2::splat(24.),
            ),
            Icon::ChevronRight,
            t!("下一个附件", "Next attachment"),
            offset < max_offset - 0.5,
        ) {
            offset = (offset + size.x + 6.).min(max_offset);
        }
    }
    let mut removed = None;
    ScrollArea::horizontal()
        .id_salt("attachment-strip")
        .max_width(viewport_width)
        .min_scrolled_width(0.)
        .auto_shrink([false, true])
        .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden)
        .horizontal_scroll_offset(offset)
        .show(&mut viewport_ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6., 0.);
                for (index, attachment) in attachments.iter().enumerate() {
                    if card::show(ui, attachment, removable, size) {
                        removed = Some(index);
                    }
                }
            });
        });
    ui.add_space(5.);
    removed
}

fn navigation(ui: &mut egui::Ui, rect: Rect, icon: Icon, label: &str, enabled: bool) -> bool {
    ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    )
    .add_enabled_ui(enabled, |ui| {
        atoms::action_button(ui, icon, label).clicked()
    })
    .inner
}
