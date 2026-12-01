use crate::domain::attachment::{
    Attachment, MAX_ATTACHMENTS, MAX_FILE_BYTES, MAX_TEXT_BYTES, MAX_TOTAL_BYTES,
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
            return Err("附件编号无效".into());
        }
        attachment.path = Some(Arc::new(self.directory.join(&attachment.id)));
        Ok(())
    }

    pub(crate) fn add_file(&self, path: &Path) -> Result<Attachment, String> {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("无法读取文件名")?;
        let file = fs::File::open(path).map_err(|_| format!("无法打开 {name}"))?;
        if !file.metadata().map_err(|_| "无法读取文件信息")?.is_file() {
            return Err("请选择文件，不能添加目录".into());
        }
        let mut bytes = Vec::new();
        file.take((MAX_FILE_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| format!("无法读取 {name}"))?;
        self.add_bytes(name, &bytes)
    }

    pub(crate) fn add_bytes(&self, name: &str, bytes: &[u8]) -> Result<Attachment, String> {
        let media_type = validate(name, bytes)?;
        fs::create_dir_all(&self.directory).map_err(|_| "无法创建附件目录")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&self.directory, fs::Permissions::from_mode(0o700))
                .map_err(|_| "无法设置附件目录权限")?;
        }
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
        let mut file = options.open(&path).map_err(|_| "无法保存附件")?;
        if file.write_all(bytes).and_then(|_| file.sync_all()).is_err() {
            let _ = fs::remove_file(&path);
            return Err("附件保存失败".into());
        }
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
        return Err("每条消息最多添加 8 个附件".into());
    }
    if existing
        .iter()
        .chain(added)
        .fold(0u64, |total, attachment| {
            total.saturating_add(attachment.byte_len)
        })
        > MAX_TOTAL_BYTES
    {
        return Err("每条消息的附件总计不能超过 20 MB".into());
    }
    Ok(())
}

pub(crate) fn hydrate(attachment: &mut Attachment) -> Result<(), String> {
    let bytes = if let Some(bytes) = &attachment.data {
        bytes.to_vec()
    } else {
        let path = attachment
            .path
            .as_ref()
            .ok_or_else(|| format!("附件 {} 的本地文件不可用，请重新添加", attachment.name))?;
        let file = fs::File::open(path.as_ref())
            .map_err(|_| format!("附件 {} 已丢失，请重新添加", attachment.name))?;
        let mut bytes = Vec::new();
        file.take((MAX_FILE_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| format!("无法读取附件 {}", attachment.name))?;
        bytes
    };
    let kind = validate(&attachment.name, &bytes)?;
    if bytes.len() as u64 != attachment.byte_len || kind != attachment.media_type {
        return Err(format!("附件 {} 内容已改变，请重新添加", attachment.name));
    }
    attachment.data = Some(bytes.into());
    Ok(())
}

fn validate(name: &str, bytes: &[u8]) -> Result<&'static str, String> {
    if bytes.is_empty() {
        return Err(format!("{name} 是空文件"));
    }
    if bytes.len() > MAX_FILE_BYTES {
        return Err(format!("{name} 超过 10 MB"));
    }
    if let Ok(format) = image::guess_format(bytes) {
        let media_type = match format {
            image::ImageFormat::Png => "image/png",
            image::ImageFormat::Jpeg => "image/jpeg",
            image::ImageFormat::WebP => "image/webp",
            _ => return Err("图片目前支持 PNG、JPEG 和 WebP".into()),
        };
        // Reject decompression bombs without decoding their pixel buffer.
        let (width, height) = image::ImageReader::with_format(std::io::Cursor::new(bytes), format)
            .into_dimensions()
            .map_err(|_| "图片文件损坏")?;
        if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 40_000_000 {
            return Err("图片尺寸过大，最多 4000 万像素".into());
        }
        return Ok(media_type);
    }
    if bytes.starts_with(b"%PDF-") {
        return Ok("application/pdf");
    }
    if name.to_ascii_lowercase().ends_with(".pdf") {
        return Err("PDF 文件无效".into());
    }
    if bytes.len() > MAX_TEXT_BYTES {
        return Err(format!("文本文件 {name} 不能超过 1 MB"));
    }
    if std::str::from_utf8(bytes).is_err()
        || bytes
            .iter()
            .any(|b| *b < 0x20 && !matches!(b, b'\n' | b'\r' | b'\t' | 0x0c))
    {
        return Err("目前支持图片、PDF 以及 UTF-8 文本和代码文件".into());
    }
    Ok("text/plain")
}

#[cfg(test)]
mod tests;
