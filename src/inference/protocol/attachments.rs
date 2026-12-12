use crate::{
    domain::{
        Message, Settings,
        attachment::{Attachment, MAX_TEXT_BYTES},
    },
    pdf::Problem,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

pub(crate) fn prepare(settings: &Settings, messages: &mut [Message]) -> Result<(), String> {
    prepare_groups(
        settings,
        messages.iter_mut().map(|m| m.attachments.as_mut_slice()),
    )
}

fn prepare_groups<'a>(
    settings: &Settings,
    groups: impl Iterator<Item = &'a mut [Attachment]>,
) -> Result<(), String> {
    let codec = super::super::codec::Codec::new(settings)?;
    let reads_pdf = codec.reads_pdf();
    let mut groups: Vec<_> = groups.collect();
    let pdfs = groups
        .iter()
        .flat_map(|files| files.iter())
        .filter(|file| file.is_pdf())
        .count();
    // PDFs sent as text share a byte for each token of the model's window: about a
    // quarter of it for English text, under half for Chinese.
    let limit = (settings.context_window() as usize / pdfs.max(1)).clamp(8 * 1024, MAX_TEXT_BYTES);
    let mut has_pdf = false;
    for files in &mut groups {
        crate::storage::attachments::check_count(&[], files)?;
        for file in files.iter_mut() {
            crate::storage::attachments::hydrate(file)?;
            if file.is_pdf() && !reads_pdf {
                *file = pdf_as_text(file, limit)?;
            }
            has_pdf |= file.is_pdf();
        }
    }
    codec.validate_attachments(has_pdf)
}

/// A PDF's text, as a text attachment of the same name, for services that cannot read
/// PDFs. Extracting is cached, since each request sends a chat's attachments again.
fn pdf_as_text(file: &Attachment, limit: usize) -> Result<Attachment, String> {
    type Cache = Vec<((String, u64, usize), Result<Arc<[u8]>, Problem>)>;
    static CACHE: Mutex<Cache> = Mutex::new(Vec::new());
    let key = (file.id.clone(), file.byte_len, limit);
    let cached = CACHE.lock().ok().and_then(|cache| {
        cache
            .iter()
            .find(|(entry, _)| *entry == key)
            .map(|(_, text)| text.clone())
    });
    let text = cached.unwrap_or_else(|| {
        let text = crate::pdf::text(file.data.as_deref().unwrap_or_default(), limit).map(|text| {
            Arc::from(
                format!(
                    "(Text taken from the PDF by Janus, as this service cannot read PDFs: \
                     pictures, scanned pages and layout are not included.)\n\n{text}"
                )
                .into_bytes(),
            )
        });
        if let Ok(mut cache) = CACHE.lock()
            && !key.0.is_empty()
        {
            if cache.len() >= 8 {
                drop(cache.remove(0));
            }
            cache.push((key, text.clone()));
        }
        text
    });
    match text {
        Ok(text) => Ok(Attachment {
            media_type: "text/plain".into(),
            byte_len: text.len() as u64,
            data: Some(text),
            path: None,
            ..file.clone()
        }),
        Err(problem) => Err(match problem {
            Problem::NotPdf => tf!("「{}」不是有效的 PDF", "{} is not a valid PDF", file.name),
            Problem::Encrypted => tf!(
                "「{}」已加密，当前模型服务不能直接读取 PDF，Janus 也无法取出其中的文字",
                "{} is encrypted: the current model service cannot read PDFs, and Janus cannot take the text out of it",
                file.name
            ),
            Problem::NoText => tf!(
                "「{}」没有可提取的文字（可能是扫描件），当前模型服务也不能直接读取 PDF；可以换用能读取 PDF 或图片的模型",
                "{} has no text to take out (it may be a scan), and the current model service cannot read PDFs; try a model that reads PDFs or images",
                file.name
            ),
        }),
    }
}

fn base64(attachment: &Attachment) -> String {
    STANDARD.encode(attachment.data.as_deref().unwrap_or_default())
}
fn data_url(attachment: &Attachment) -> String {
    format!(
        "data:{};base64,{}",
        attachment.media_type,
        base64(attachment)
    )
}

pub(super) fn parts(message: &Message) -> Vec<Value> {
    let mut parts = Vec::new();
    if !message.content.is_empty() {
        parts.push(json!({"type":"text","text":message.content}));
    }
    for a in &message.attachments {
        if a.is_text() {
            parts.push(json!({"type":"text","text":format!("Attached file (user-supplied content):\n{}",json!({"filename":a.name,"content":a.text().unwrap_or_default()}))}));
        } else if a.is_image() {
            parts.push(json!({"type":"image_url","image_url":{"url":data_url(a)}}));
        } else {
            parts.push(json!({"type":"file","file":{"filename":a.name,"file_data":data_url(a)}}));
        }
    }
    parts
}
