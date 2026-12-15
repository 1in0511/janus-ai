use crate::domain::attachment::{
    Attachment, MAX_ATTACHMENTS, MAX_DOCUMENT_BYTES, MAX_FILE_BYTES, MAX_TEXT_BYTES,
    MAX_TOTAL_BYTES,
};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

#[derive(Clone)]
pub(crate) struct Repository {
    directory: PathBuf,
}

impl Repository {
    pub(crate) fn new(database: &Path) -> Self {
        Self {
            directory: database.with_file_name("attachments"),
        }
    }

    pub(crate) fn bind(&self, attachment: &mut Attachment) -> Result<(), String> {
        if attachment.id.len() != 48 || !attachment.id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(t!("附件编号无效", "The attachment ID is invalid").into());
        }
        attachment.path = Some(Arc::new(self.directory.join(&attachment.id)));
        Ok(())
    }

    pub(crate) fn add_file(&self, path: &Path) -> Result<Attachment, String> {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or(t!("无法读取文件名", "Could not read the file name"))?;
        // Looked at before it is opened: opening a named pipe waits for a writer.
        let metadata =
            fs::metadata(path).map_err(|_| tf!("无法打开 {name}", "Could not open {name}"))?;
        if metadata.is_dir() {
            return Err(t!(
                "请选择文件，不能添加文件夹",
                "Choose a file; folders can't be added"
            )
            .into());
        }
        if !metadata.is_file() {
            return Err(tf!("{name} 不是普通文件", "{name} is not a regular file"));
        }
        let file =
            fs::File::open(path).map_err(|_| tf!("无法打开 {name}", "Could not open {name}"))?;
        // A camera's photo may run past the size kept, and is made smaller below.
        let picture = name.rsplit_once('.').is_some_and(|(_, extension)| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "bmp" | "tif" | "tiff" | "heic" | "heif"
            )
        });
        // A notebook mostly of pictures is far smaller once they are left out below.
        let limit = if crate::office::kind(name).is_some()
            || picture
            || crate::office::notebook::notebook(name)
        {
            MAX_DOCUMENT_BYTES
        } else {
            MAX_FILE_BYTES
        };
        let mut bytes = Vec::new();
        file.take((limit + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| tf!("无法读取 {name}", "Could not read {name}"))?;
        self.add_bytes(name, &bytes)
    }

    pub(crate) fn add_bytes(&self, name: &str, bytes: &[u8]) -> Result<Attachment, String> {
        // A photo from an iPhone is kept as JPEG.
        let converted;
        let bytes = match crate::workspace::tools::image::from_heif(bytes) {
            Some(jpeg) => {
                converted = jpeg.map_err(|error| tf!("{}：{}", "{}: {}", name, error))?;
                converted.as_slice()
            }
            None => bytes,
        };
        if (crate::office::kind(name).is_some() || image::guess_format(bytes).is_ok())
            && bytes.len() > MAX_DOCUMENT_BYTES
        {
            return Err(tf!("{name} 超过 50 MB", "{name} exceeds 50 MB"));
        }
        // A picture larger than is kept, as a camera takes, is made smaller first, as it
        // would be to send it anyway.
        let shrunk;
        let bytes = match crate::workspace::tools::image::kept_smaller(bytes, MAX_FILE_BYTES)
            .map_err(|error| tf!("{}：{}", "{}: {}", name, error))?
        {
            Some((smaller, _)) => {
                shrunk = smaller;
                shrunk.as_slice()
            }
            None => bytes,
        };
        let text;
        let (bytes, media_type) = match crate::office::kind(name) {
            // Word, Excel, PowerPoint, OpenDocument, EPUB and RTF files are kept as their text, which every model
            // reads. One already kept that way, as in a backup, is text as it is.
            Some(kind) if kind.holds(bytes) => {
                text = crate::office::text(kind, bytes, MAX_TEXT_BYTES - 1024)
                    .map_err(|error| tf!("{}：{}", "{}: {}", name, error))?;
                (text.as_bytes(), text_type(name, text.as_bytes())?)
            }
            // A notebook is kept without the base64 of its pictures, which would fill a
            // model's window and which it could not see.
            None if crate::office::notebook::notebook(name)
                && bytes.len() <= MAX_DOCUMENT_BYTES
                && std::str::from_utf8(bytes).is_ok() =>
            {
                text = crate::office::notebook::compact(
                    std::str::from_utf8(bytes).unwrap_or_default(),
                )
                .0;
                (text.as_bytes(), text_type(name, text.as_bytes())?)
            }
            _ => match validate(name, bytes) {
                Ok(media_type) => (bytes, media_type),
                // Text in GBK, Big5, Shift-JIS, EUC-KR, UTF-16 or Windows-1252, as Excel and Notepad on Windows
                // often save it, is kept as UTF-8.
                Err(error) if std::str::from_utf8(bytes).is_err() && !not_text(bytes) => {
                    match crate::platform::encoding::decode(bytes) {
                        Some((decoded, _)) => {
                            text = decoded;
                            (text.as_bytes(), text_type(name, text.as_bytes())?)
                        }
                        None => return Err(error),
                    }
                }
                // A log with terminal colour codes, or a text with a stray control
                // character such as the end-of-file mark old editors wrote, is kept
                // without them.
                Err(error) if rough_text(bytes) && !name.to_ascii_lowercase().ends_with(".pdf") => {
                    text = plain(std::str::from_utf8(bytes).unwrap_or_default());
                    match text_type(name, text.as_bytes()) {
                        Ok(media_type) => (text.as_bytes(), media_type),
                        Err(_) => return Err(error),
                    }
                }
                Err(error) => return Err(error),
            },
        };
        // A picture too large for a service to take is kept smaller.
        let scaled;
        let (bytes, media_type) = match media_type
            .starts_with("image/")
            .then(|| crate::workspace::tools::image::sendable(bytes))
            .transpose()
            .map_err(|error| tf!("{}：{}", "{}: {}", name, error))?
            .flatten()
        {
            Some((smaller, kind)) => {
                scaled = smaller;
                (scaled.as_slice(), kind)
            }
            None => (bytes, media_type),
        };
        let made = !self.directory.exists();
        fs::create_dir_all(&self.directory).map_err(|_| {
            t!(
                "无法创建附件目录",
                "Could not create the attachments folder"
            )
        })?;
        // Kept to you where the file system can say so; a drive that takes no
        // permissions (FAT, exFAT) still holds attachments.
        #[cfg(unix)]
        if made {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.directory, fs::Permissions::from_mode(0o700));
        }
        #[cfg(not(unix))]
        let _ = made;
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = format!(
            "{:032x}{:08x}{:08x}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = self.directory.join(&id);
        let mut options = fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&path)
            .map_err(|_| t!("无法保存附件", "Could not save the attachment"))?;
        if file.write_all(bytes).and_then(|_| file.sync_all()).is_err() {
            let _ = fs::remove_file(&path);
            return Err(t!("附件保存失败", "Could not save the attachment").into());
        }
        // The file's name lasts through a power cut as its bytes do, before a saved chat
        // refers to it: ext4 and xfs write the folder apart from the file.
        #[cfg(target_os = "linux")]
        let _ = fs::File::open(&self.directory).and_then(|folder| folder.sync_all());
        Ok(Attachment {
            id,
            name: name.chars().take(255).collect(),
            media_type: media_type.into(),
            byte_len: bytes.len() as u64,
            path: Some(Arc::new(path)),
            data: None,
        })
    }
}

pub(crate) fn check_count(existing: &[Attachment], added: &[Attachment]) -> Result<(), String> {
    if existing.len() + added.len() > MAX_ATTACHMENTS {
        return Err(t!(
            "每条消息最多添加 8 个附件",
            "You can add up to 8 attachments per message"
        )
        .into());
    }
    if existing
        .iter()
        .chain(added)
        .fold(0u64, |total, attachment| {
            total.saturating_add(attachment.byte_len)
        })
        > MAX_TOTAL_BYTES
    {
        return Err(t!(
            "每条消息的附件总计不能超过 20 MB",
            "Attachments in one message can't exceed 20 MB in total"
        )
        .into());
    }
    Ok(())
}

pub(crate) fn hydrate(attachment: &mut Attachment) -> Result<(), String> {
    let bytes = if let Some(bytes) = &attachment.data {
        bytes.to_vec()
    } else {
        let path = attachment.path.as_ref().ok_or_else(|| {
            tf!(
                "附件 {} 的本地文件不可用，请重新添加",
                "The local file for attachment {} is unavailable. Add it again.",
                attachment.name
            )
        })?;
        let file = fs::File::open(path.as_ref()).map_err(|_| {
            tf!(
                "附件 {} 已丢失，请重新添加",
                "Attachment {} is missing. Add it again.",
                attachment.name
            )
        })?;
        let mut bytes = Vec::new();
        file.take((MAX_FILE_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| {
                tf!(
                    "无法读取附件 {}",
                    "Could not read attachment {}",
                    attachment.name
                )
            })?;
        bytes
    };
    let kind = validate(&attachment.name, &bytes)?;
    if bytes.len() as u64 != attachment.byte_len || kind != attachment.media_type {
        return Err(tf!(
            "附件 {} 内容已改变，请重新添加",
            "Attachment {} has changed. Add it again.",
            attachment.name
        ));
    }
    attachment.data = Some(bytes.into());
    Ok(())
}

pub(crate) fn validate(name: &str, bytes: &[u8]) -> Result<&'static str, String> {
    if bytes.is_empty() {
        return Err(tf!("{name} 是空文件", "{name} is empty"));
    }
    if bytes.len() > MAX_FILE_BYTES {
        return Err(tf!("{name} 超过 10 MB", "{name} exceeds 10 MB"));
    }
    if let Ok(format) = image::guess_format(bytes) {
        let media_type = match format {
            image::ImageFormat::Png => "image/png",
            image::ImageFormat::Jpeg => "image/jpeg",
            image::ImageFormat::WebP => "image/webp",
            // Some formats are known by two letters, as "P2" or "BM" may start a text.
            _ if text_type(name, bytes).is_ok() => return text_type(name, bytes),
            // Sent as PNG or JPEG.
            image::ImageFormat::Bmp => "image/bmp",
            image::ImageFormat::Tiff => "image/tiff",
            _ => {
                return Err(t!(
                    "图片目前支持 PNG、JPEG、WebP、BMP 和 TIFF",
                    "Images must be PNG, JPEG, WebP, BMP or TIFF"
                )
                .into());
            }
        };
        // Reject decompression bombs without decoding their pixel buffer.
        let (width, height) = image::ImageReader::with_format(std::io::Cursor::new(bytes), format)
            .into_dimensions()
            .map_err(|_| t!("图片文件损坏", "The image file is corrupted"))?;
        if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 40_000_000 {
            return Err(t!(
                "图片尺寸过大，最多 4000 万像素",
                "The image is too large (40 megapixels at most)"
            )
            .into());
        }
        return Ok(media_type);
    }
    // Readers take a PDF whose header comes after a few stray bytes, such as a byte
    // order mark or a blank line some web apps put first, as long as it is named one.
    let named_pdf = name.to_ascii_lowercase().ends_with(".pdf");
    if bytes.starts_with(b"%PDF-")
        || named_pdf
            && bytes[..bytes.len().min(1024)]
                .windows(5)
                .any(|w| w == b"%PDF-")
    {
        return Ok("application/pdf");
    }
    if named_pdf {
        return Err(t!("PDF 文件无效", "The PDF file is invalid").into());
    }
    text_type(name, bytes)
}

/// Text as a file keeps: without terminal colour codes and other control
/// characters, which a copied log often has and a text file may not.
pub(crate) fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next_if(char::is_ascii_graphic) {
                // CSI: parameters, then one final character from @ to ~.
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                // OSC, as a terminal title or link: up to BEL or ESC \.
                Some(']') => {
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' || (c == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                // Any other escape is the one character after it.
                _ => {}
            },
            '\n' | '\r' | '\t' | '\u{c}' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Whether `bytes` are a picture, a PDF or too long, rather than text in an encoding
/// other than UTF-8.
fn not_text(bytes: &[u8]) -> bool {
    bytes.is_empty()
        || bytes.len() > MAX_FILE_BYTES
        || image::guess_format(bytes).is_ok()
        || bytes.starts_with(b"%PDF-")
}

/// Whether `bytes` are UTF-8 text with a few control characters in it, rather than
/// a binary file: no NUL, and control characters other than ESC in at most one
/// byte in sixteen (or two in a short file).
fn rough_text(bytes: &[u8]) -> bool {
    let stray =
        |b: &&u8| (**b < 0x20 && !matches!(**b, b'\n' | b'\r' | b'\t' | 0x0c)) || **b == 0x7f;
    let strays = bytes.iter().filter(stray).count();
    let escapes = bytes.iter().filter(|b| **b == 0x1b).count();
    strays > 0
        && (strays - escapes) * 16 <= bytes.len().max(32)
        && !not_text(bytes)
        && !bytes.contains(&0)
        && std::str::from_utf8(bytes).is_ok()
}

/// The type of `bytes` as text: UTF-8 within the size limit, with no control
/// characters but white space.
fn text_type(name: &str, bytes: &[u8]) -> Result<&'static str, String> {
    if bytes.is_empty() {
        return Err(tf!("{name} 是空文件", "{name} is empty"));
    }
    // Text too long for a model's window is sent in part.
    if bytes.len() > MAX_FILE_BYTES {
        return Err(tf!(
            "文本文件 {name} 不能超过 10 MB",
            "Text file {name} can't exceed 10 MB"
        ));
    }
    if std::str::from_utf8(bytes).is_err()
        || bytes
            .iter()
            .any(|b| *b < 0x20 && !matches!(b, b'\n' | b'\r' | b'\t' | 0x0c))
    {
        return Err(t!(
            "目前支持图片、PDF、Word、Excel、PowerPoint、OpenDocument、EPUB、RTF、邮件（.eml、.msg）、压缩包（.zip、.tar、.tar.gz、.gz）以及 UTF-8 文本和代码文件",
            "Images, PDFs, Word, Excel, PowerPoint, OpenDocument, EPUB and RTF files, emails (.eml, .msg), archives (.zip, .tar, .tar.gz, .gz), and UTF-8 text and code files are supported"
        )
        .into());
    }
    Ok("text/plain")
}

#[cfg(test)]
mod tests;
