use crate::{
    domain::attachment::{Attachment, AttachmentKind},
    ui::{
        atoms::{self, Icon, TooltipExt},
        theme,
    },
};
use eframe::egui::{self, Align, Rect, RichText, Stroke};

const PREVIEW_SIZE: f32 = 32.;

pub(super) fn size(context: &egui::Context) -> egui::Vec2 {
    egui::vec2(174., (theme::font_size(context) * 2. + 18.).max(48.))
}

pub(super) fn show(
    ui: &mut egui::Ui,
    attachment: &Attachment,
    removable: bool,
    size: egui::Vec2,
) -> bool {
    let font = theme::font_size(ui.ctx());
    let colors = theme::palette(ui.ctx());
    // A click on the card, not on its remove button, shows the attachment.
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    if response.clicked() {
        crate::ui::components::attachment_preview::request(ui.ctx(), attachment);
    }
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &attachment.name)
    });
    ui.painter().rect(
        rect,
        8,
        colors.main,
        Stroke::new(ui.ctx().pixels_per_point().recip(), colors.neutral(233)),
        egui::StrokeKind::Inside,
    );
    response.tooltip(&attachment.name);
    let mut content = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(&attachment.id)
            .max_rect(rect)
            .layout(egui::Layout::top_down(Align::Min)),
    );
    let preview_rect = Rect::from_center_size(
        egui::pos2(rect.left() + 8. + PREVIEW_SIZE / 2., rect.center().y),
        egui::Vec2::splat(PREVIEW_SIZE),
    );
    preview(&mut content, attachment, preview_rect);
    let close_rect = Rect::from_center_size(
        egui::pos2(rect.right() - 4. - 12., rect.center().y),
        egui::Vec2::splat(24.),
    );
    let text_left = preview_rect.right() + 8.;
    let text_right = if removable {
        close_rect.left() - 3.
    } else {
        rect.right() - 8.
    };
    let title_height = font + 1.;
    let detail_height = (font - 4.).max(10.) + 3.;
    let text_top = rect.center().y - (title_height + 1. + detail_height) / 2.;
    let title_rect = Rect::from_min_size(
        egui::pos2(text_left, text_top),
        egui::vec2((text_right - text_left).max(0.), title_height),
    );
    text(
        &mut content,
        title_rect,
        RichText::new(&attachment.name)
            .size(font - 2.)
            .color(colors.neutral(80)),
    )
    .tooltip(&attachment.name);
    text(
        &mut content,
        Rect::from_min_size(
            egui::pos2(text_left, title_rect.bottom() + 1.),
            egui::vec2(title_rect.width(), detail_height),
        ),
        RichText::new(attachment.description())
            .size((font - 4.).max(10.))
            .color(colors.neutral(150)),
    );
    if removable {
        let mut close = content.new_child(
            egui::UiBuilder::new()
                .max_rect(close_rect)
                .layout(egui::Layout::top_down(Align::Min)),
        );
        return atoms::action_button(&mut close, Icon::Close, t!("移除附件", "Remove attachment"))
            .clicked();
    }
    false
}

fn text(ui: &mut egui::Ui, rect: Rect, text: RichText) -> egui::Response {
    ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::top_down(Align::Min)),
    )
    // Not selectable, so a click on the name or size reaches the card and shows it.
    .add(egui::Label::new(text).truncate().selectable(false))
}

fn preview(ui: &mut egui::Ui, attachment: &Attachment, rect: Rect) {
    ui.painter()
        .rect_filled(rect, 6, theme::palette(ui.ctx()).input);
    let icon = match attachment.kind() {
        AttachmentKind::Image => Icon::ImageFile,
        AttachmentKind::Pdf => Icon::PdfFile,
        AttachmentKind::Code => Icon::CodeFile,
        AttachmentKind::Text => Icon::TextFile,
    };
    if attachment.is_image() {
        // The loader in egui 0.31 expects a literal filesystem path, not a
        // percent-encoded URL. Stored paths include "Application Support".
        let uri = if attachment.data.is_some() {
            Some(format!("bytes://attachments/{}", attachment.id))
        } else {
            attachment
                .path
                .as_ref()
                .map(|path| format!("file://{}", path.display()))
        };
        // A small copy, made away from the window, where the picture is of a kind one
        // can be made of.
        let thumbnail = uri
            .as_deref()
            .and_then(|uri| crate::ui::pictures::thumbnail(uri, &attachment.media_type));
        if let Some(uri) = thumbnail.as_ref().or(uri.as_ref()) {
            crate::ui::pictures::drawn(ui.ctx(), uri);
        }
        let image = match (&attachment.data, uri, thumbnail) {
            (Some(bytes), Some(uri), Some(thumbnail)) => {
                ui.ctx().include_bytes(uri, bytes.clone());
                Some(egui::Image::new(thumbnail))
            }
            (None, Some(_), Some(thumbnail)) => Some(egui::Image::new(thumbnail)),
            (Some(bytes), Some(uri), None) => Some(egui::Image::from_bytes(uri, bytes.clone())),
            (None, Some(uri), None) => Some(egui::Image::new(uri)),
            _ => None,
        };
        if let Some(image) = image {
            let image = image.fit_to_exact_size(rect.size()).corner_radius(5);
            match image.load_for_size(ui.ctx(), rect.size()) {
                Ok(egui::load::TexturePoll::Ready { texture }) => {
                    let aspect = texture.size.x / texture.size.y;
                    let uv_size = if aspect > 1. {
                        egui::vec2(aspect.recip(), 1.)
                    } else {
                        egui::vec2(1., aspect)
                    };
                    image
                        .uv(Rect::from_center_size(egui::pos2(0.5, 0.5), uv_size))
                        .paint_at(ui, rect);
                    return;
                }
                Ok(egui::load::TexturePoll::Pending { .. }) => {
                    ui.put(
                        Rect::from_center_size(rect.center(), egui::Vec2::splat(14.)),
                        egui::Spinner::new().size(14.),
                    );
                    return;
                }
                Err(_) => {
                    ui.interact(
                        rect,
                        ui.make_persistent_id("preview-unavailable"),
                        egui::Sense::hover(),
                    )
                    .tooltip(t!(
                        "图片预览不可用，请检查文件是否完整",
                        "Image preview unavailable. Check that the file is intact."
                    ));
                }
            }
        }
    }
    let (uri, svg) = icon.svg();
    egui::Image::from_bytes(uri, svg)
        .tint(theme::palette(ui.ctx()).neutral(125))
        .paint_at(
            ui,
            Rect::from_center_size(rect.center(), egui::Vec2::splat(22.)),
        );
}
