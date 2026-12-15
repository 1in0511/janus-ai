use eframe::egui::{self, ScrollArea, Ui};
use std::hash::Hash;

#[cfg(target_os = "macos")]
const BRIDGE_ID: egui::Id = egui::Id::NULL;

#[cfg(target_os = "macos")]
#[derive(Clone)]
pub struct Region {
    pub id: egui::Id,
    pub layer: egui::LayerId,
    pub rect: egui::Rect,
    pub content_height: f32,
    pub offset: f32,
}

#[cfg(target_os = "macos")]
pub fn enable_native(context: &egui::Context, enabled: bool) {
    context.data_mut(|data| data.insert_temp(BRIDGE_ID, enabled));
}

#[cfg(target_os = "macos")]
pub fn reserve_native_width(context: &egui::Context, width: f32) {
    context.data_mut(|data| data.insert_temp(BRIDGE_ID, width));
}

#[cfg(target_os = "macos")]
pub fn take_regions(context: &egui::Context) -> Vec<Region> {
    context.data_mut(|data| data.remove_temp(BRIDGE_ID).unwrap_or_default())
}

#[cfg(target_os = "macos")]
pub fn request_offset(context: &egui::Context, id: egui::Id, offset: f32) {
    context.data_mut(|data| data.insert_temp(id.with("native-offset"), offset));
    context.request_repaint();
}

pub(crate) fn request_bottom(ui: &Ui, salt: impl Hash) {
    let id = ui.make_persistent_id(egui::Id::new(salt));
    ui.data_mut(|data| data.insert_temp(id.with("scroll-bottom"), true));
}

/// Asks a view not shown before to open at its bottom, as a chat opens on its newest
/// message whether or not new output is followed. It asks over its first few frames:
/// the bottom is found from the size the content had the frame before, which the first
/// frame does not know and the next few still settle.
pub(crate) fn open_at_bottom(ui: &Ui, salt: impl Hash) {
    const SETTLING: u8 = 3;
    let id = ui.make_persistent_id(egui::Id::new(salt));
    let shown_before = egui::scroll_area::State::load(ui.ctx(), id).is_some();
    // Scrolled by the reader meanwhile, the view stays where they took it.
    let wheel = ui.input(|input| input.raw_scroll_delta != egui::Vec2::ZERO);
    ui.data_mut(|data| {
        let opening = id.with("opening");
        let scrolled = wheel || data.get_temp::<f32>(id.with("native-offset")).is_some();
        let left = data
            .get_temp::<u8>(opening)
            .unwrap_or(if shown_before { 0 } else { SETTLING });
        let left = if scrolled { 0 } else { left };
        // The first frame is drawn again at the bottom before it is shown; the next
        // ones, which may hold a click, keep to it as the content settles.
        if left == SETTLING {
            data.insert_temp(id.with("scroll-bottom"), true);
        } else if left > 0 {
            data.insert_temp(id.with("scroll-settle"), true);
        }
        data.insert_temp(opening, left.saturating_sub(1));
    });
}

pub(crate) fn show<R>(
    ui: &mut Ui,
    salt: impl Hash,
    area: ScrollArea,
    contents: impl FnOnce(&mut Ui) -> R,
) -> egui::scroll_area::ScrollAreaOutput<R> {
    let id = ui.make_persistent_id(egui::Id::new(&salt));
    let bottom = ui.data_mut(|data| {
        data.remove_temp::<bool>(id.with("scroll-bottom"))
            .unwrap_or(false)
    });
    if bottom {
        let mut state = egui::scroll_area::State::default();
        if let Some(previous) = egui::scroll_area::State::load(ui.ctx(), id) {
            state.offset = previous.offset;
        }
        state.store(ui.ctx(), id);
    }
    let settle = ui.data_mut(|data| {
        data.remove_temp::<bool>(id.with("scroll-settle"))
            .unwrap_or(false)
    });
    let area = area.id_salt(salt);
    let area = if bottom || settle {
        area.stick_to_bottom(true).animated(false)
    } else {
        area
    };
    #[cfg(target_os = "macos")]
    let native = ui
        .ctx()
        .data(|data| data.get_temp::<bool>(BRIDGE_ID).unwrap_or(false));
    #[cfg(target_os = "macos")]
    let reserved_width = if native {
        ui.ctx()
            .data(|data| data.get_temp::<f32>(BRIDGE_ID).unwrap_or(0.))
    } else {
        0.
    };
    #[cfg(target_os = "macos")]
    let area = if native {
        let offset = ui
            .ctx()
            .data_mut(|data| data.remove_temp::<f32>(id.with("native-offset")));
        let area = if let Some(offset) = offset.filter(|_| !bottom) {
            // Stop any old egui momentum/animation when the native control takes over.
            let mut state = egui::scroll_area::State::default();
            state.offset.y = offset;
            state.store(ui.ctx(), id);
            area.vertical_scroll_offset(offset)
                .stick_to_bottom(false)
                .animated(false)
        } else {
            area
        };
        area.max_width((ui.available_width() - reserved_width).max(0.))
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
    } else {
        area
    };
    let output = area.show(ui, contents);
    if bottom {
        ui.ctx()
            .request_discard("scroll to the newly submitted message");
    }
    #[cfg(target_os = "macos")]
    if native && ui.is_enabled() && ui.is_visible() {
        let mut rect = output.inner_rect;
        rect.max.x += reserved_width;
        let rect = rect.intersect(ui.clip_rect());
        let overflow = output.content_size.y - output.inner_rect.height();
        if rect.is_positive() && rect.width() >= 20. && overflow > 0.5 {
            ui.ctx().data_mut(|data| {
                data.get_temp_mut_or_default::<Vec<Region>>(BRIDGE_ID)
                    .push(Region {
                        id: output.id,
                        layer: ui.layer_id(),
                        rect,
                        content_height: rect.height() + overflow,
                        offset: output.state.offset.y,
                    });
            });
        }
    }
    output
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    fn frame(context: &egui::Context, height: f32) -> egui::scroll_area::ScrollAreaOutput<()> {
        let mut output = None;
        let _ = context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400., 300.),
                )),
                ..Default::default()
            },
            |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    output = Some(show(
                        ui,
                        "streaming-test",
                        ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .stick_to_bottom(true),
                        |ui| {
                            ui.set_height(height);
                        },
                    ));
                });
            },
        );
        output.unwrap()
    }

    #[test]
    fn native_drag_unsticks_streaming_content_until_returning_to_bottom() {
        let context = egui::Context::default();
        enable_native(&context, true);
        let initial = frame(&context, 1200.);
        assert!(initial.state.offset.y > 800.);
        request_offset(&context, initial.id, 100.);
        let dragged = frame(&context, 1200.);
        assert_eq!(dragged.state.offset.y, 100.);
        assert_eq!(frame(&context, 1500.).state.offset.y, 100.);
        request_offset(&context, initial.id, 2000.);
        let bottom = frame(&context, 1500.);
        assert_eq!(
            bottom.state.offset.y,
            bottom.content_size.y - bottom.inner_rect.height()
        );
        assert!(frame(&context, 1600.).state.offset.y > bottom.state.offset.y);
    }

    #[test]
    fn fitting_content_has_no_native_overlay() {
        let context = egui::Context::default();
        enable_native(&context, true);
        frame(&context, 100.);
        assert!(take_regions(&context).is_empty());
        frame(&context, 1000.);
        let regions = take_regions(&context);
        assert_eq!(regions.len(), 1);
        assert!(regions[0].content_height > regions[0].rect.height());
        assert!(take_regions(&context).is_empty());
    }

    #[test]
    fn persistent_native_scrollbar_reserves_space_without_narrowing_its_viewport() {
        let context = egui::Context::default();
        enable_native(&context, true);
        let overlay = frame(&context, 1000.);
        let _ = take_regions(&context);
        reserve_native_width(&context, 16.);
        let persistent = frame(&context, 1000.);
        assert_eq!(
            persistent.inner_rect.width(),
            overlay.inner_rect.width() - 16.
        );
        let regions = take_regions(&context);
        assert_eq!(regions[0].rect.width(), overlay.inner_rect.width());
    }
}
