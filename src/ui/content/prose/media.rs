use super::{
    inline::{InlineStyle, label},
    tree::{self, Node},
};
use crate::ui::atoms::TooltipExt;
use base64::Engine;
use eframe::egui;
use pulldown_cmark::{Event, Tag};
use std::hash::{Hash, Hasher};

pub(super) fn image(ui: &mut egui::Ui, node: &Node<'_>, style: InlineStyle<'_>) {
    let Event::Start(Tag::Image {
        dest_url, title, ..
    }) = &node.event
    else {
        return;
    };
    let alt = tree::text(&node.children);
    let source = source(dest_url);
    let result = source.as_ref().and_then(|source| {
        let image = egui::Image::new(source.clone())
            .max_width(ui.available_width())
            .alt_text(&alt)
            .corner_radius(crate::ui::theme::BUTTON_CORNER_RADIUS);
        match image.load_for_size(ui.ctx(), ui.available_size()) {
            Ok(_) => Some(ui.add(image).tooltip(if title.is_empty() {
                alt.as_str()
            } else {
                title.as_ref()
            })),
            Err(_) => None,
        }
    });
    if let Some(response) = result {
        if let Some(url) = style.link {
            if response
                .interact(egui::Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                super::inline::follow(ui, url, style);
            }
        }
        if let Some(stream) = style.stream {
            stream.block_tail(response.rect);
        }
    } else {
        let text = if alt.is_empty() {
            "图片加载失败".into()
        } else {
            format!("图片：{alt}")
        };
        label(
            ui,
            &text,
            InlineStyle {
                weak: true,
                ..style
            },
        );
    }
}

fn source(url: &str) -> Option<egui::ImageSource<'static>> {
    if let Some(data) = url.strip_prefix("data:") {
        let (metadata, data) = data.split_once(',')?;
        let bytes = if metadata.ends_with(";base64") {
            base64::engine::general_purpose::STANDARD
                .decode(data)
                .ok()?
        } else {
            percent_encoding::percent_decode_str(data).collect()
        };
        let extension = match metadata.split(';').next()? {
            "image/svg+xml" => "svg",
            "image/png" => "png",
            "image/jpeg" => "jpg",
            "image/webp" => "webp",
            _ => return None,
        };
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        url.hash(&mut hash);
        Some(egui::ImageSource::Bytes {
            uri: format!("bytes://markdown-image/{:x}.{extension}", hash.finish()).into(),
            bytes: bytes.into(),
        })
    } else {
        let url = if url.starts_with("file:///") {
            // egui's file loader expects a native path after the file:// prefix.
            let path = reqwest::Url::parse(url).ok()?.to_file_path().ok()?;
            format!("file://{}", path.to_str()?)
        } else if url.contains("://") {
            url.to_owned()
        } else {
            format!("file://{url}")
        };
        Some(egui::ImageSource::Uri(url.into()))
    }
}
