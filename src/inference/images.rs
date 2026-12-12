//! Pictures a model draws arrive inside its reply as base64 data. Each one is saved
//! once, under the data directory, and goes into the reply as a Markdown image: it
//! shows where the model put it, stays with the chat, and when the conversation is
//! sent again it costs a link instead of megabytes of text.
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

fn save(mime: &str, data: &str) -> Result<String, &'static str> {
    let extension = match mime.trim().to_ascii_lowercase().as_str() {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/webp" => "webp",
        _ => {
            return Err(t!(
                "模型画了一张 Janus 无法显示的图片",
                "The model drew a picture in a format Janus cannot show"
            ));
        }
    };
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
    let digest = Sha256::digest(&bytes);
    let name: String = digest[..16].iter().map(|b| format!("{b:02x}")).collect();
    let directory = directory();
    let path = directory.join(format!("{name}.{extension}"));
    let failed = t!("无法保存模型画的图片", "Could not save the model's picture");
    if !path.is_file() {
        std::fs::create_dir_all(&directory).map_err(|_| failed)?;
        let partial = directory.join(format!(".{name}.{}.partial", std::process::id()));
        std::fs::write(&partial, &bytes)
            .and_then(|()| std::fs::rename(&partial, &path))
            .map_err(|_| {
                let _ = std::fs::remove_file(&partial);
                failed
            })?;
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

        assert!(markdown("image/gif", PIXEL).contains("无法显示"));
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
    fn drawing_models_are_known_by_name() {
        assert!(draws("google/gemini-2.5-flash-image"));
        assert!(draws("gemini-3-pro-image-preview"));
        assert!(draws("openai/gpt-5-image-mini"));
        assert!(!draws("gpt-5.1"));
        assert!(!draws("llama-3.2-11b-vision-instruct"));
    }
}
