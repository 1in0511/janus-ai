use super::{
    inline::{InlineStyle, label},
    tree::{self, Node},
};
use crate::ui::atoms::{Icon, MenuItem, TooltipExt, context_menu};
use base64::Engine;
use eframe::egui;
use pulldown_cmark::{Event, Tag};
use std::{
    collections::HashSet,
    hash::{Hash, Hasher},
    path::Path,
};

/// Remote image URLs the user chose to load during this run. Model output picks image
/// addresses, and fetching one on sight would let a prompt-injected reply send data to
/// any server just by being displayed.
const REMOTE_IMAGES: &str = "markdown-remote-images";
/// Large enough for screenshots and diagrams; a bigger file is read whole into memory.
const LOCAL_IMAGE_LIMIT: u64 = 20 * 1024 * 1024;

enum Source {
    Ready(egui::ImageSource<'static>),
    Remote { url: String, host: String },
    Unavailable,
}

pub(super) fn image(ui: &mut egui::Ui, node: &Node<'_>, style: InlineStyle<'_>) {
    let Event::Start(Tag::Image {
        dest_url, title, ..
    }) = &node.event
    else {
        return;
    };
    let alt = tree::text(&node.children);
    let folder = crate::ui::content::file_links::folder(ui.ctx());
    let source = match source(dest_url, folder.as_deref()) {
        Source::Ready(source) => Some(source),
        Source::Remote { url, .. } if ui.data_mut(|data| remote_images(data).contains(&url)) => {
            Some(egui::ImageSource::Uri(url.into()))
        }
        Source::Remote { url, host } => return ask_to_load(ui, url, &host, style),
        Source::Unavailable => None,
    };
    let source_uri = match &source {
        Some(egui::ImageSource::Uri(uri) | egui::ImageSource::Bytes { uri, .. }) => uri.to_string(),
        _ => String::new(),
    };
    if !source_uri.is_empty() {
        crate::ui::pictures::drawn(ui.ctx(), &source_uri);
    }
    let result = source.and_then(|source| {
        let image = egui::Image::new(source)
            .max_width(ui.available_width())
            .alt_text(&alt)
            .corner_radius(crate::ui::theme::BUTTON_CORNER_RADIUS);
        let poll = image.load_for_size(ui.ctx(), ui.available_size()).ok()?;
        let ready = matches!(poll, egui::load::TexturePoll::Ready { .. });
        // A picture loading again after it was let go keeps the room it had.
        let image = match crate::ui::pictures::last_size(ui.ctx(), &source_uri) {
            Some(size) if !ready && size.x > 0. => {
                image.fit_to_exact_size(size * (ui.available_width() / size.x).min(1.))
            }
            _ => image,
        };
        let response = ui.add(image).tooltip(if title.is_empty() {
            alt.as_str()
        } else {
            title.as_ref()
        });
        if ready {
            crate::ui::pictures::shown(ui.ctx(), &source_uri, response.rect.size());
        }
        Some(response)
    });
    if let Some(response) = result {
        if let Some(path) = saved_file(&source_uri) {
            let response = response.interact(egui::Sense::click());
            let items = [MenuItem::new(
                t!("保存图片…", "Save image…"),
                Icon::ImageFile,
            )];
            if context_menu(ui, &response, &items) == Some(0) {
                save_copy(ui.ctx(), &path);
            }
        }
        if let Some(url) = style.link
            && response
                .interact(egui::Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
        {
            super::inline::follow(ui, url, style);
        }
        if let Some(stream) = style.stream {
            stream.block_tail(response.rect);
        }
    } else {
        let text = if alt.is_empty() {
            t!("图片加载失败", "Failed to load image").into()
        } else {
            tf!("图片：{alt}", "Image: {alt}")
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

/// The file behind a picture shown from this computer, such as one a model drew.
fn saved_file(uri: &str) -> Option<std::path::PathBuf> {
    uri.strip_prefix("file://").map(std::path::PathBuf::from)
}

/// Copies the picture at `path` to where the user chooses.
fn save_copy(context: &egui::Context, path: &Path) {
    let name = path
        .file_name()
        .map_or("image.png".into(), |name| name.to_string_lossy());
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("png");
    if let Ok(Some(target)) = crate::platform::dialogs::choose_save(
        t!("保存图片", "Save image"),
        &name,
        (t!("图片", "Image"), extension),
    ) && let Err(error) = std::fs::copy(path, &target)
    {
        crate::ui::components::toast::post(
            context,
            tf!(
                "无法保存图片：{error}",
                "The image could not be saved: {error}"
            ),
            true,
        );
    }
}

fn ask_to_load(ui: &mut egui::Ui, url: String, host: &str, style: InlineStyle<'_>) {
    let response = ui
        .add(egui::Button::new(
            egui::RichText::new(tf!("加载图片（{host}）", "Load image ({host})")).weak(),
        ))
        .tooltip(&url);
    if response.clicked() {
        ui.data_mut(|data| remote_images(data).insert(url));
        ui.ctx().request_repaint();
    }
    if let Some(stream) = style.stream {
        stream.block_tail(response.rect);
    }
}

fn remote_images(data: &mut egui::util::IdTypeMap) -> &mut HashSet<String> {
    data.get_temp_mut_or_default(egui::Id::new(REMOTE_IMAGES))
}

/// Where the picture at `url` comes from. A relative path is a file in the chat's
/// folder, where the model saves what it draws, and none when the chat has no folder.
fn source(url: &str, folder: Option<&Path>) -> Source {
    if let Some(data) = url.strip_prefix("data:") {
        return embedded(url, data).map_or(Source::Unavailable, Source::Ready);
    }
    let local = match reqwest::Url::parse(url) {
        Ok(parsed) if matches!(parsed.scheme(), "http" | "https") => {
            return match parsed.host_str() {
                Some(host) => Source::Remote {
                    host: host.to_owned(),
                    url: parsed.into(),
                },
                None => Source::Unavailable,
            };
        }
        Ok(parsed) if parsed.scheme() == "file" => parsed
            .to_file_path()
            .ok()
            .and_then(|path| local_file(&path)),
        // A one-letter scheme is a Windows drive, as in C:\image.png.
        Ok(parsed) if parsed.scheme().len() > 1 => None,
        _ => {
            let found = |url: &str| {
                let path = Path::new(url);
                // Rooted, as `/image.png` is, though on Windows it names no drive.
                if path.has_root() {
                    local_file(path)
                } else {
                    folder.and_then(|folder| local_file(&folder.join(path)))
                }
            };
            // Markdown writes a space in a path as `%20`.
            found(url).or_else(|| {
                let decoded = percent_encoding::percent_decode_str(url)
                    .decode_utf8()
                    .ok()?;
                (decoded != url).then(|| found(&decoded)).flatten()
            })
        }
    };
    local.map_or(Source::Unavailable, Source::Ready)
}

fn embedded(url: &str, data: &str) -> Option<egui::ImageSource<'static>> {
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
}

/// Only regular files within the size limit load: egui's file loader reads the whole
/// path, so a device such as /dev/zero or a huge file would never finish.
fn local_file(path: &Path) -> Option<egui::ImageSource<'static>> {
    // Absolute, so the path checked here is the one egui reads, which on Windows drops
    // a leading slash. Resolving it is a string operation and touches no file. A chat
    // folder on Windows is in the `\\?\C:\…` form, which is not a network share; one
    // that is, `\\?\UNC\…`, becomes `\\host\…` and is refused below.
    let path = std::path::absolute(janus::paths::plain(path)).ok()?;
    let text = path.to_str()?;
    if network_path(text) {
        return None;
    }
    let metadata = std::fs::metadata(&path).ok()?;
    (metadata.is_file() && (1..=LOCAL_IMAGE_LIMIT).contains(&metadata.len()))
        // egui's file loader expects a native path after the file:// prefix.
        .then(|| egui::ImageSource::Uri(format!("file://{text}").into()))
}

/// Paths starting `\\`, `//` or `\??\` name network shares on Windows, and merely
/// opening one sends the user's NTLM credentials to the named host.
fn network_path(path: &str) -> bool {
    let separator = |byte: &u8| matches!(byte, b'/' | b'\\');
    let bytes = path.as_bytes();
    bytes
        .get(..2)
        .is_some_and(|start| start.iter().all(separator))
        || (bytes.first().is_some_and(separator) && bytes.get(1..3) == Some(b"??".as_slice()))
}
