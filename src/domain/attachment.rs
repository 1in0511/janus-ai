use serde::{Deserialize, Serialize};
use std::{
    hash::{Hash, Hasher},
    path::PathBuf,
    sync::Arc,
};

pub(crate) const MAX_ATTACHMENTS: usize = 8;
pub(crate) const MAX_FILE_BYTES: usize = 10 * 1024 * 1024;
/// An Office file, e-mail or archive is kept as its text, so a larger one is taken.
pub(crate) const MAX_DOCUMENT_BYTES: usize = 50 * 1024 * 1024;
pub(crate) const MAX_TOTAL_BYTES: u64 = 20 * 1024 * 1024;
pub(crate) const MAX_TEXT_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AttachmentKind {
    Image,
    Pdf,
    Code,
    Text,
}

/// Only metadata is persisted in messages. Owned files live beside the database;
/// request workers hydrate bytes without copying them through the UI or SQLite.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Attachment {
    pub id: String,
    pub name: String,
    pub media_type: String,
    pub byte_len: u64,
    #[serde(skip)]
    pub path: Option<Arc<PathBuf>>,
    #[serde(skip)]
    pub data: Option<Arc<[u8]>>,
}

impl Hash for Attachment {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
        self.name.hash(state);
        self.media_type.hash(state);
        self.byte_len.hash(state);
    }
}

impl Attachment {
    pub(crate) fn kind(&self) -> AttachmentKind {
        if self.is_image() {
            AttachmentKind::Image
        } else if self.is_pdf() {
            AttachmentKind::Pdf
        } else {
            let path = std::path::Path::new(&self.name);
            let extension = path
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            if matches!(
                extension.as_str(),
                "rs" | "py"
                    | "js"
                    | "jsx"
                    | "ts"
                    | "tsx"
                    | "html"
                    | "htm"
                    | "css"
                    | "scss"
                    | "svg"
                    | "json"
                    | "jsonl"
                    | "yaml"
                    | "yml"
                    | "toml"
                    | "xml"
                    | "sh"
                    | "bash"
                    | "zsh"
                    | "c"
                    | "h"
                    | "cc"
                    | "cpp"
                    | "hpp"
                    | "go"
                    | "java"
                    | "kt"
                    | "swift"
                    | "rb"
                    | "php"
                    | "sql"
                    | "vue"
                    | "svelte"
                    | "lua"
                    | "r"
                    | "conf"
                    | "ini"
            ) || matches!(
                self.name.to_ascii_lowercase().as_str(),
                "dockerfile" | "makefile" | ".env" | ".gitignore"
            ) {
                AttachmentKind::Code
            } else {
                AttachmentKind::Text
            }
        }
    }

    pub(crate) fn type_label(&self) -> String {
        if self.is_pdf() {
            return "PDF".into();
        }
        std::path::Path::new(&self.name)
            .extension()
            .and_then(|value| value.to_str())
            .filter(|value| !value.is_empty() && value.len() <= 8 && value.is_ascii())
            .map(str::to_ascii_uppercase)
            .unwrap_or_else(|| {
                if self.is_image() {
                    t!("图片", "Image")
                } else {
                    t!("文本", "Text")
                }
                .into()
            })
    }
    pub(crate) fn is_image(&self) -> bool {
        self.media_type.starts_with("image/")
    }
    pub(crate) fn is_pdf(&self) -> bool {
        self.media_type == "application/pdf"
    }
    pub(crate) fn is_text(&self) -> bool {
        self.media_type == "text/plain"
    }

    pub(crate) fn text(&self) -> Option<&str> {
        self.is_text()
            .then_some(self.data.as_deref())
            .flatten()
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
    }

    pub(crate) fn description(&self) -> String {
        let size = if self.byte_len >= 1024 * 1024 {
            format!("{:.1} MB", self.byte_len as f64 / (1024. * 1024.))
        } else {
            format!("{} KB", self.byte_len.div_ceil(1024))
        };
        format!("{} · {size}", self.type_label())
    }
}
