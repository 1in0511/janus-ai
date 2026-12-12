//! Pictures a model draws arrive inside its reply as base64 data. Each one is saved
//! once, under the data directory, and goes into the reply as a Markdown image: it
//! shows where the model put it, stays with the chat, and when the conversation is
//! sent again it costs a link instead of megabytes of text.
use crate::domain::{Message, Role, attachment::Attachment};
use base64::Engine;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::PathBuf;

/// The most a picture may take; larger ones would not be shown anyway.
const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;

fn directory() -> PathBuf {
    #[cfg(test)]
    return std::env::temp_dir().join(format!("janus-test-images-{}", std::process::id()));
    #[cfg(not(test))]
    janus::paths::data_directory().join("images")
}

/// Whether `model` is one that draws pictures, by the naming the services share
/// (`gemini-2.5-flash-image`, `gpt-5-image-mini`).
pub(super) fn draws(model: &str) -> bool {
    model.to_ascii_lowercase().contains("-image")
}

/// The picture as Markdown, to go into the reply where the model put it, or a short
/// note when it cannot be kept. `data` is base64 text and `mime` its type.
pub(super) fn markdown(mime: &str, data: &str) -> String {
    match save(mime, data) {
        Ok(url) => format!("\n\n![{}](<{url}>)\n\n", t!("图片", "Image")),
        Err(error) => format!("\n\n*{error}*\n\n"),
    }
}

/// The pictures in an `images` list as OpenRouter and gateways like it send them:
/// `{"type": "image_url", "image_url": {"url": "data:image/png;base64,…"}}`.
pub(super) fn listed(images: &Value) -> String {
    let mut text = String::new();
    for image in images.as_array().into_iter().flatten() {
        let Some(url) = image
            .pointer("/image_url/url")
            .or_else(|| image.get("url"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        if let Some((mime, data)) = url
            .strip_prefix("data:")
            .and_then(|rest| rest.split_once(";base64,"))
        {
            text.push_str(&markdown(mime, data));
        } else if url.starts_with("https://") || url.starts_with("http://") {
            text.push_str(&format!("\n\n![{}](<{url}>)\n\n", t!("图片", "Image")));
        }
    }
    text
}

/// Gemini's part for a picture, unless it is one of the drafts a thinking model shows
/// on the way to its answer.
pub(super) fn gemini_part(part: &Value) -> Option<(&str, &str)> {
    if part["thought"] == true {
        return None;
    }
    let inline = part.get("inlineData").or_else(|| part.get("inline_data"))?;
    let mime = inline
        .get("mimeType")
        .or_else(|| inline.get("mime_type"))
        .and_then(Value::as_str)?;
    mime.starts_with("image/")
        .then_some(())
        .and(inline["data"].as_str())
        .map(|data| (mime, data))
}

pub(super) fn is_gemini_picture(part: &Value) -> bool {
    part.get("inlineData")
        .or_else(|| part.get("inline_data"))
        .is_some()
}

/// The pictures a model drew in `text` that are still on disk, in order.
fn drawn(text: &str) -> Vec<PathBuf> {
    let directory = directory();
    text.split("](<file://")
        .skip(1)
        .filter_map(|rest| {
            let url = format!("file://{}", rest.split_once(">)")?.0);
            let path = reqwest::Url::parse(&url).ok()?.to_file_path().ok()?;
            (path.parent() == Some(directory.as_path()) && path.is_file()).then_some(path)
        })
        .collect()
}

/// Gives the message after the latest reply with pictures the model drew those
/// pictures, as images: a model sees only text in its earlier replies, and asking
/// for a change to a picture needs the picture.
pub(super) fn carry_drawn(messages: &mut [Message]) {
    let Some(reply) = messages.iter().rposition(|message| {
        message.role == Role::Assistant && !drawn(&message.content).is_empty()
    }) else {
        return;
    };
    let pictures = drawn(&messages[reply].content);
    let Some(next) = messages
        .get_mut(reply + 1)
        .filter(|message| message.role == Role::User)
    else {
        return;
    };
    use crate::domain::attachment::{MAX_ATTACHMENTS, MAX_FILE_BYTES, MAX_TOTAL_BYTES};
    let mut room = MAX_ATTACHMENTS
        .saturating_sub(next.attachments.len())
        .min(4);
    let mut bytes_left = MAX_TOTAL_BYTES.saturating_sub(
        next.attachments
            .iter()
            .map(|attachment| attachment.byte_len)
            .sum(),
    );
    // The last ones the reply shows, ahead of what the user attached. A picture that
    // would not pass as an attachment of its own (too large, or not what it says it is)
    // is left out rather than stopping the message.
    for path in pictures.iter().rev() {
        if room == 0 {
            break;
        }
        let Some(data) = std::fs::metadata(path)
            .ok()
            .filter(|metadata| metadata.len() <= (MAX_FILE_BYTES as u64).min(bytes_left))
            .and_then(|_| std::fs::read(path).ok())
        else {
            continue;
        };
        let name = path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        let Some(media_type) = crate::storage::attachments::validate(&name, &data)
            .ok()
            .filter(|media_type| media_type.starts_with("image/"))
        else {
            continue;
        };
        room -= 1;
        bytes_left = bytes_left.saturating_sub(data.len() as u64);
        next.attachments.insert(
            0,
            Attachment {
                id: String::new(),
                name,
                media_type: media_type.into(),
                byte_len: data.len() as u64,
                path: None,
                data: Some(data.into()),
            },
        );
    }
}

fn save(mime: &str, data: &str) -> Result<String, &'static str> {
    let unsupported = t!(
        "模型画了一张 Janus 无法显示的图片",
        "The model drew a picture in a format Janus cannot show"
    );
    if !mime.trim().to_ascii_lowercase().starts_with("image/") {
        return Err(unsupported);
    }
    let too_large = t!(
        "模型画的图片超过 20 MiB，未保存",
        "The model's picture is over 20 MiB and was not kept"
    );
    if data.len() / 4 * 3 > MAX_IMAGE_BYTES + 3 {
        return Err(too_large);
    }
    let engine = base64::engine::general_purpose::STANDARD;
    let bytes = engine
        .decode(data.trim())
        .or_else(|_| {
            let compact: String = data.split_ascii_whitespace().collect();
            engine.decode(compact)
        })
        .map_err(|_| {
            t!(
                "模型返回的图片数据已损坏",
                "The model's picture data is damaged"
            )
        })?;
    if bytes.is_empty() {
        return Err(t!(
            "模型返回的图片数据已损坏",
            "The model's picture data is damaged"
        ));
    }
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(too_large);
    }
    // Named for what the bytes are, whatever type the service gave them.
    let extension = match image::guess_format(&bytes) {
        Ok(image::ImageFormat::Png) => "png",
        Ok(image::ImageFormat::Jpeg) => "jpg",
        Ok(image::ImageFormat::WebP) => "webp",
        _ => return Err(unsupported),
    };
    let digest = Sha256::digest(&bytes);
    let name: String = digest[..16].iter().map(|b| format!("{b:02x}")).collect();
    let directory = directory();
    let path = directory.join(format!("{name}.{extension}"));
    let failed = t!("无法保存模型画的图片", "Could not save the model's picture");
    if !path.is_file() {
        // Written beside it under a name of its own, so the same picture arriving twice
        // at once (a retried request) never leaves a half-written file.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let partial = directory.join(format!(
            ".{name}.{}.{}.partial",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let written = std::fs::create_dir_all(&directory)
            .and_then(|()| std::fs::write(&partial, &bytes))
            .and_then(|()| std::fs::rename(&partial, &path));
        if written.is_err() {
            let _ = std::fs::remove_file(&partial);
            if !path.is_file() {
                return Err(failed);
            }
        }
    }
    reqwest::Url::from_file_path(&path)
        .map(String::from)
        .map_err(|()| failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";

    fn path_in(text: &str) -> PathBuf {
        let url = text
            .split_once("](<")
            .and_then(|(_, rest)| rest.split_once(">)"))
            .map(|(url, _)| url)
            .unwrap();
        reqwest::Url::parse(url).unwrap().to_file_path().unwrap()
    }

    #[test]
    fn pictures_are_saved_once_and_shown_by_path() {
        let first = markdown("image/png", PIXEL);
        assert!(first.starts_with("\n\n![图片](<file://"), "{first}");
        let path = path_in(&first);
        assert_eq!(
            std::fs::read(&path).unwrap(),
            base64::engine::general_purpose::STANDARD
                .decode(PIXEL)
                .unwrap()
        );
        assert_eq!(markdown("image/png", PIXEL), first);
        let wrapped = PIXEL
            .as_bytes()
            .chunks(20)
            .map(|c| std::str::from_utf8(c).unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(markdown("image/png", &wrapped), first);

        // A GIF, and a type that is not a picture at all.
        assert!(markdown("image/gif", "R0lGODlhAQABAAAAACw=").contains("无法显示"));
        assert!(markdown("text/plain", PIXEL).contains("无法显示"));
        assert!(markdown("image/png", "not base64!").contains("已损坏"));
        assert!(markdown("image/png", "").contains("已损坏"));

        let listed = listed(&serde_json::json!([
            {"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{PIXEL}")}},
            {"type": "image_url", "image_url": {"url": "https://example.com/a.png"}},
            {"type": "image_url", "image_url": {"url": "file:///etc/passwd"}},
        ]));
        assert_eq!(
            listed,
            format!("{first}\n\n![图片](<https://example.com/a.png>)\n\n")
        );
    }

    #[test]
    fn the_message_after_a_drawn_picture_carries_it() {
        let picture = markdown("image/png", PIXEL);
        let mut messages = vec![
            Message::text(Role::User, "Draw a cat"),
            Message::text(
                Role::Assistant,
                format!("Here.{picture}And one more.{picture}"),
            ),
            Message::text(Role::User, "Make it blue"),
            Message::text(Role::Assistant, "Done."),
            Message::text(Role::User, "Thanks"),
        ];
        let elsewhere = format!(
            "![x](<{}>)",
            reqwest::Url::from_file_path(std::env::temp_dir().join("x.png")).unwrap()
        );
        messages[3].content = elsewhere;
        carry_drawn(&mut messages);
        assert_eq!(messages[2].attachments.len(), 2);
        assert_eq!(messages[2].attachments[0].media_type, "image/png");
        assert!(messages[4].attachments.is_empty());
        assert!(messages[0].attachments.is_empty());
    }

    #[test]
    fn pictures_are_named_for_what_they_are_and_bad_ones_are_not_carried() {
        // A PNG the service calls a JPEG is kept as the PNG it is.
        let picture = markdown("image/jpeg", PIXEL);
        assert!(path_in(&picture).extension().unwrap() == "png", "{picture}");
        assert!(markdown("image/png", "aGVsbG8=").contains("无法显示"));
        // Pictures that would not pass as attachments are left out, not sent to fail.
        let directory = directory();
        std::fs::create_dir_all(&directory).unwrap();
        let damaged = directory.join("00damaged00.png");
        std::fs::write(&damaged, b"\x89PNG\r\n\x1a\nnot really").unwrap();
        let huge = directory.join("00huge00.png");
        std::fs::write(
            &huge,
            vec![0u8; crate::domain::attachment::MAX_FILE_BYTES + 1],
        )
        .unwrap();
        let link = |path: &std::path::Path| {
            format!("![x](<{}>)", reqwest::Url::from_file_path(path).unwrap())
        };
        let mut messages = vec![
            Message::text(
                Role::Assistant,
                format!("{picture}{}{}", link(&damaged), link(&huge)),
            ),
            Message::text(Role::User, "Again"),
        ];
        carry_drawn(&mut messages);
        let carried: Vec<_> = messages[1]
            .attachments
            .iter()
            .map(|attachment| attachment.media_type.as_str())
            .collect();
        assert_eq!(carried, ["image/png"]);
        // Nor past what a message may carry in all.
        let mut messages = vec![
            Message::text(Role::Assistant, picture),
            Message::text(Role::User, "Again"),
        ];
        messages[1].attachments.push(Attachment {
            id: "big".into(),
            name: "big.bin".into(),
            media_type: "application/pdf".into(),
            byte_len: crate::domain::attachment::MAX_TOTAL_BYTES,
            path: None,
            data: None,
        });
        carry_drawn(&mut messages);
        assert_eq!(messages[1].attachments.len(), 1);
        std::fs::remove_file(damaged).unwrap();
        std::fs::remove_file(huge).unwrap();
    }

    #[test]
    fn drawing_models_are_known_by_name() {
        assert!(draws("google/gemini-2.5-flash-image"));
        assert!(draws("gemini-3-pro-image-preview"));
        assert!(draws("openai/gpt-5-image-mini"));
        assert!(!draws("gpt-5.1"));
        assert!(!draws("llama-3.2-11b-vision-instruct"));
    }
}
