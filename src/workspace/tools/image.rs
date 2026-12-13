//! `view_image`: a picture in the workspace, for models that take images. It reaches
//! the model after the round, as the user would attach it, so every API can carry it.
use super::super::{Workspace, paths::denied};
use crate::domain::attachment::Attachment;
use image::{DynamicImage, ImageFormat, ImageReader, imageops::FilterType};
use serde_json::{Value, json};
use std::{io::Read, path::Path, sync::Arc};

/// Files larger than this are not read.
const MAX_FILE: u64 = 20 << 20;
/// Pictures with more pixels than this are not decoded.
const MAX_PIXELS: u64 = 40_000_000;
/// The longer side is scaled down to this: about what models look at anyway.
const MAX_SIDE: u32 = 1568;
/// A picture within the side limit is sent as it is up to this size, and none is sent
/// larger unless it is already small.
const MAX_SENT: usize = 3 << 20;
/// A picture is not made smaller than this to fit the size limit.
const MIN_SIDE: u32 = 256;

pub(super) fn view(workspace: &Workspace, args: &Value) -> Result<(Value, Attachment), String> {
    let relative = super::string(args, "path")?;
    let dir = workspace.dir()?;
    let path = workspace.locate(&dir, relative, false)?;
    let file = dir
        .open(&path)
        .map_err(|error| denied(&error, t!("无法打开文件", "Cannot open the file")))?;
    let metadata = file
        .metadata()
        .map_err(|_| t!("无法读取文件信息", "Cannot read the file information"))?;
    if !metadata.is_file() {
        return Err(t!("只能查看普通文件", "Only regular files can be viewed").into());
    }
    if metadata.len() > MAX_FILE {
        return Err(t!("图片超过 20 MiB", "The image exceeds 20 MiB").into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| t!("无法读取文件", "Cannot read the file"))?;
    let name = Path::new(relative)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| relative.to_owned());
    let (attachment, mut output) = picture(bytes, name)?;
    output["path"] = json!(relative);
    output["note"] = json!("The image follows in the next message.");
    Ok((output, attachment))
}

/// A picture as the model is sent it, scaled down and re-encoded as needed, with its size
/// and the size it is shown at, as `view_image` reports them. MCP tools' pictures too.
pub(crate) fn picture(bytes: Vec<u8>, name: String) -> Result<(Attachment, Value), String> {
    let (sent, media_type, width, height, scaled) = prepare(bytes)?;
    let attachment = Attachment {
        id: format!("view-image-{}", sent.len()),
        name,
        media_type: media_type.into(),
        byte_len: sent.len() as u64,
        path: None,
        data: Some(Arc::from(sent)),
    };
    let mut size = json!({"width": width, "height": height});
    if let Some((sent_width, sent_height)) = scaled {
        size["shown_at"] = json!(format!("{sent_width}x{sent_height}"));
    }
    Ok((attachment, size))
}

/// A picture the user attaches, made smaller when a service would refuse it as it is:
/// Claude takes no picture over a few megabytes or 8000 pixels a side. Others are kept
/// as they are, at full detail.
pub(crate) fn sendable(bytes: &[u8]) -> Result<Option<(Vec<u8>, &'static str)>, String> {
    let reader = ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok();
    // BMP and TIFF pictures are sent as PNG or JPEG, which every service takes.
    let taken = reader
        .as_ref()
        .and_then(ImageReader::format)
        .is_some_and(|format| {
            matches!(
                format,
                ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP
            )
        });
    let side = reader
        .and_then(|reader| reader.into_dimensions().ok())
        .map_or(0, |(width, height)| width.max(height));
    if taken && bytes.len() <= MAX_SENT && side < 8000 {
        return Ok(None);
    }
    let (sent, media_type, ..) = prepare(bytes.to_vec())?;
    Ok(Some((sent, media_type)))
}

/// The picture as it is sent: its bytes, media type, size, and the size it was scaled
/// to, if it was.
type Prepared = (Vec<u8>, &'static str, u32, u32, Option<(u32, u32)>);

fn prepare(bytes: Vec<u8>) -> Result<Prepared, String> {
    let format = image::guess_format(&bytes).map_err(|_| {
        t!(
            "不是可识别的图片：支持 PNG、JPEG、WebP、BMP 和 TIFF",
            "Not a recognized image: PNG, JPEG, WebP, BMP and TIFF are supported"
        )
    })?;
    let media_type = match format {
        ImageFormat::Png => "image/png",
        ImageFormat::Jpeg => "image/jpeg",
        ImageFormat::WebP => "image/webp",
        // Sent as PNG or JPEG.
        ImageFormat::Bmp | ImageFormat::Tiff => "",
        _ => {
            return Err(t!(
                "图片格式不支持：支持 PNG、JPEG、WebP、BMP 和 TIFF",
                "Unsupported image format: PNG, JPEG, WebP, BMP and TIFF are supported"
            )
            .into());
        }
    };
    let reader = || ImageReader::with_format(std::io::Cursor::new(&bytes), format);
    let (width, height) = reader()
        .into_dimensions()
        .map_err(|_| t!("图片文件损坏", "The image file is corrupted"))?;
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(t!(
            "图片尺寸过大，最多 4000 万像素",
            "The image is too large (40 megapixels at most)"
        )
        .into());
    }
    if !media_type.is_empty() && width.max(height) <= MAX_SIDE && bytes.len() <= MAX_SENT {
        return Ok((bytes, media_type, width, height, None));
    }
    let mut picture = reader()
        .decode()
        .map_err(|_| t!("图片文件损坏", "The image file is corrupted"))?;
    if width.max(height) > MAX_SIDE {
        picture = picture.resize(MAX_SIDE, MAX_SIDE, FilterType::Triangle);
    }
    // Pictures that really have see-through parts stay PNG; the rest go as JPEG, much
    // smaller. Both are 8 bits a channel, whatever the file held.
    let transparent =
        picture.color().has_alpha() && picture.to_rgba8().pixels().any(|pixel| pixel[3] < 255);
    loop {
        let (format, media_type, encoded) = if transparent {
            (
                ImageFormat::Png,
                "image/png",
                DynamicImage::ImageRgba8(picture.to_rgba8()),
            )
        } else {
            (
                ImageFormat::Jpeg,
                "image/jpeg",
                DynamicImage::ImageRgb8(picture.to_rgb8()),
            )
        };
        let mut sent = std::io::Cursor::new(Vec::new());
        encoded
            .write_to(&mut sent, format)
            .map_err(|_| t!("无法编码图片", "Could not encode the image"))?;
        let sent = sent.into_inner();
        let (sent_width, sent_height) = (picture.width(), picture.height());
        // Services refuse pictures over a few megabytes: a detailed one is made
        // smaller until it fits.
        if sent.len() <= MAX_SENT || sent_width.max(sent_height) <= MIN_SIDE {
            let scaled = (sent_width, sent_height) != (width, height);
            return Ok((
                sent,
                media_type,
                width,
                height,
                scaled.then_some((sent_width, sent_height)),
            ));
        }
        picture = picture.resize(
            sent_width * 3 / 4,
            sent_height * 3 / 4,
            FilterType::Triangle,
        );
    }
}

#[cfg(test)]
pub(crate) mod tests;
