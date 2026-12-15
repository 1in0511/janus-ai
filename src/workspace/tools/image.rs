//! `view_image`: a picture in the workspace, for models that take images. It reaches
//! the model after the round, as the user would attach it, so every API can carry it.
use super::super::{Workspace, paths::denied};
use crate::domain::attachment::Attachment;
use image::{
    DynamicImage, ImageDecoder, ImageFormat, ImageReader, imageops::FilterType,
    metadata::Orientation,
};
use serde_json::{Value, json};
use std::{io::Read, path::Path, sync::Arc};

/// Files larger than this are not read.
const MAX_FILE: u64 = 20 << 20;
/// Pictures with more pixels than this are not decoded: 100 megapixels, as a medium
/// format camera takes, at most 400 MB while it is made smaller.
const MAX_PIXELS: u64 = 100_000_000;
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
    let file = crate::workspace::open_to_read(&dir, &path)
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
    let upright = ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()
        .is_none_or(|reader| orientation(reader) == Orientation::NoTransforms);
    if upright && !refused(bytes) {
        return Ok(None);
    }
    let (sent, media_type, ..) = prepare(bytes.to_vec())?;
    Ok(Some((sent, media_type)))
}

/// Whether a service would refuse `bytes` as a picture as they are: other than PNG,
/// JPEG or WebP, over a few megabytes, or 8000 pixels a side or more. Only the header
/// is read.
pub(crate) fn refused(bytes: &[u8]) -> bool {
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
    !(taken && bytes.len() <= MAX_SENT && side < 8000)
}

/// A picture too large to keep as it is, of `limit` bytes or more pixels than a
/// service takes, made smaller as it would be to send it; `None` for any other bytes.
pub(crate) fn kept_smaller(
    bytes: &[u8],
    limit: usize,
) -> Result<Option<(Vec<u8>, &'static str)>, String> {
    let Ok(format) = image::guess_format(bytes) else {
        return Ok(None);
    };
    if !matches!(
        format,
        ImageFormat::Png
            | ImageFormat::Jpeg
            | ImageFormat::WebP
            | ImageFormat::Bmp
            | ImageFormat::Tiff
    ) {
        return Ok(None);
    }
    let pixels = ImageReader::with_format(std::io::Cursor::new(bytes), format)
        .into_dimensions()
        .map_or(0, |(width, height)| u64::from(width) * u64::from(height));
    if bytes.len() <= limit && pixels <= 40_000_000 {
        return Ok(None);
    }
    prepare(bytes.to_vec()).map(|(sent, media_type, ..)| Some((sent, media_type)))
}

/// How a picture's pixels are to be turned to stand as it was taken: a phone stores a
/// photo taken upright as a landscape one with a note to turn it, which a copy written
/// again would lose.
fn orientation<R: std::io::BufRead + std::io::Seek>(reader: ImageReader<R>) -> Orientation {
    reader
        .into_decoder()
        .ok()
        .and_then(|mut decoder| decoder.orientation().ok())
        .unwrap_or(Orientation::NoTransforms)
}

/// Whether bytes are a HEIF picture, as iPhones take photos (HEIC), by the brand of
/// their `ftyp` box.
fn heif(bytes: &[u8]) -> bool {
    bytes.get(4..8) == Some(b"ftyp")
        && bytes.get(8..12).is_some_and(|brand| {
            matches!(
                brand,
                b"heic" | b"heix" | b"hevc" | b"hevx" | b"heim" | b"heis" | b"mif1" | b"msf1"
            )
        })
}

/// A HEIF picture as JPEG, converted by macOS's own `sips`; `None` if the bytes are
/// not one. Elsewhere there is nothing to convert it with, and the error says so. Only
/// for pictures the user chose: `sips` runs outside the command sandbox.
pub(crate) fn from_heif(bytes: &[u8]) -> Option<Result<Vec<u8>, String>> {
    if !heif(bytes) {
        return None;
    }
    #[cfg(target_os = "macos")]
    {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let failed = || {
            t!(
                "无法转换这张 HEIC 图片，可以先导出为 JPEG",
                "This HEIC picture could not be converted; export it as JPEG first"
            )
            .to_owned()
        };
        let directory = std::env::temp_dir().join(format!(
            "janus-heif-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let converted = (|| {
            std::fs::create_dir_all(&directory).ok()?;
            let (input, output) = (directory.join("in.heic"), directory.join("out.jpg"));
            std::fs::write(&input, bytes).ok()?;
            let status = std::process::Command::new("/usr/bin/sips")
                .args(["-s", "format", "jpeg"])
                .arg(&input)
                .arg("--out")
                .arg(&output)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .ok()?;
            status
                .success()
                .then(|| std::fs::read(&output).ok())
                .flatten()
        })();
        let _ = std::fs::remove_dir_all(&directory);
        Some(
            converted
                .filter(|jpeg| image::guess_format(jpeg).ok() == Some(ImageFormat::Jpeg))
                .ok_or_else(failed),
        )
    }
    #[cfg(not(target_os = "macos"))]
    Some(Err(t!(
        "这台电脑上无法读取 HEIC 图片，可以先导出为 JPEG",
        "HEIC pictures cannot be read on this computer; export them as JPEG first"
    )
    .into()))
}

/// The picture as it is sent: its bytes, media type, size, and the size it was scaled
/// to, if it was.
type Prepared = (Vec<u8>, &'static str, u32, u32, Option<(u32, u32)>);

fn prepare(bytes: Vec<u8>) -> Result<Prepared, String> {
    // Converting runs the system's decoder outside the command sandbox, which a picture
    // the model made should not reach: it converts one itself, in the sandbox.
    if heif(&bytes) {
        return Err(t!(
            "HEIC 图片需要先用命令转换为 JPEG（macOS 上可用 sips -s format jpeg 输入.heic --out 输出.jpg）",
            "HEIC pictures must be converted to JPEG with a command first (on macOS: sips -s format jpeg in.heic --out out.jpg)"
        )
        .into());
    }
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
    let turn = orientation(reader());
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(t!(
            "图片尺寸过大，最多 1 亿像素",
            "The image is too large (100 megapixels at most)"
        )
        .into());
    }
    if !media_type.is_empty()
        && turn == Orientation::NoTransforms
        && width.max(height) <= MAX_SIDE
        && bytes.len() <= MAX_SENT
    {
        return Ok((bytes, media_type, width, height, None));
    }
    let mut picture = reader()
        .decode()
        .map_err(|_| t!("图片文件损坏", "The image file is corrupted"))?;
    // Turned as it was taken, so neither the model nor the preview sees it on its side.
    picture.apply_orientation(turn);
    let (width, height) = (picture.width(), picture.height());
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
