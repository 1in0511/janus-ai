use crate::{
    domain::{
        Message, Settings,
        attachment::{Attachment, MAX_TEXT_BYTES},
    },
    pdf::Problem,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use janus_context::{attachment_budget, attachment_ends, attachment_tokens, fair_shares};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

pub(crate) fn prepare(settings: &Settings, messages: &mut [Message]) -> Result<(), String> {
    if settings.model_takes_images(&settings.model) || super::super::images::draws(&settings.model)
    {
        super::super::images::carry_drawn(messages);
    }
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
    // A PDF sent as text takes a byte for each token of the model's window: about a
    // quarter of it for English text, under half for Chinese. The limit is the same
    // however many PDFs the chat has, so what was sent before is sent the same again.
    let limit = (settings.context_window() as usize).clamp(8 * 1024, MAX_TEXT_BYTES);
    let mut has_pdf = false;
    let count = groups.len();
    // A chat with pictures in it can go on with a model the catalog says reads no
    // pictures: those sent before go as a note, so the service does not refuse the chat.
    let blind = settings.model_images(&settings.model) == Some(false);
    for (index, files) in groups.iter_mut().enumerate() {
        crate::storage::attachments::check_count(&[], files)?;
        let earlier = index + 1 < count;
        for file in files.iter_mut() {
            if earlier && blind && file.is_image() {
                *file = text_attachment(
                    file,
                    "(A picture was sent here; this model cannot see pictures.)".as_bytes(),
                );
                continue;
            }
            match crate::storage::attachments::hydrate(file) {
                Ok(()) => {}
                // One sent before and gone since, or left out of a backup, goes as a note,
                // so it does not stop the chat; the message being sent must have its own.
                Err(error) if earlier => {
                    *file = text_attachment(
                        file,
                        format!("(This attachment is no longer available: {error})").into_bytes(),
                    );
                    continue;
                }
                Err(error) => return Err(error),
            }
            if file.is_image() {
                as_sent(file);
            }
            let as_file = file.is_pdf() && reads_pdf && fits_as_pdf(file, settings);
            // Claude refuses encrypted PDFs, even ones that open without a password, so
            // those go as their text where they have any.
            let protected =
                as_file && crate::pdf::protected(file.data.as_deref().unwrap_or_default());
            if file.is_pdf() && (!as_file || protected) {
                match pdf_as_text(file, limit) {
                    Ok(text) => *file = text,
                    Err(_) if protected => {}
                    // A PDF sent before goes as a note, so it does not stop the chat.
                    Err(error) if earlier => {
                        *file = text_attachment(
                            file,
                            format!("(Janus could not send this PDF to the model: {error})")
                                .into_bytes(),
                        );
                    }
                    Err(error) => return Err(error),
                }
            }
            has_pdf |= file.is_pdf();
        }
        // Text that would take most of the window, such as a long log, goes as its start
        // and end. The files of a message share three quarters of the window.
        let shares = fair_shares(
            files
                .iter()
                .map(|file| file.text().map_or(0, attachment_tokens)),
            attachment_budget(settings.context_window() as usize),
        );
        for (file, share) in files.iter_mut().zip(shares) {
            if share.allowed < share.needed
                && let Some(text) = file.text()
            {
                let shorter = shortened(text, share.allowed);
                *file = text_attachment(file, shorter.into_bytes());
            }
        }
    }
    codec.validate_attachments(has_pdf)
}

/// A picture an older Janus kept as it was attached, made smaller as one attached now
/// is kept where a service would refuse it (over a few megabytes or 8000 pixels a
/// side), so the chat it is in can go on. Each is made smaller once while Janus runs.
fn as_sent(file: &mut Attachment) {
    type Sent = (String, u64, Arc<[u8]>, &'static str);
    static SENT: Mutex<Vec<Sent>> = Mutex::new(Vec::new());
    let Some(data) = file
        .data
        .clone()
        .filter(|data| crate::workspace::tools::image::refused(data))
    else {
        return;
    };
    let key = (file.id.clone(), file.byte_len);
    let found = SENT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .find(|(id, len, ..)| !id.is_empty() && (id, len) == (&key.0, &key.1))
        .map(|(.., bytes, media_type)| (bytes.clone(), *media_type));
    let (bytes, media_type) = match found {
        Some(found) => found,
        None => match crate::workspace::tools::image::sendable(&data) {
            Ok(Some((smaller, media_type))) => {
                let smaller: Arc<[u8]> = smaller.into();
                if !key.0.is_empty() {
                    let mut sent = SENT
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    // A few megabytes each.
                    if sent.len() >= 8 {
                        sent.remove(0);
                    }
                    sent.push((key.0, key.1, smaller.clone(), media_type));
                }
                (smaller, media_type)
            }
            // As it is: the service says what it makes of it.
            _ => return,
        },
    };
    file.byte_len = bytes.len() as u64;
    file.media_type = media_type.into();
    file.data = Some(bytes);
}

/// Whether a text attachment goes whole in a `window`-token window, on its own.
pub(crate) fn fits_window(text: &str, window: usize) -> bool {
    attachment_tokens(text) <= attachment_budget(window)
}

fn shortened(text: &str, share: usize) -> String {
    let (start, end) = attachment_ends(text, share);
    let omitted = text.len() - start.len() - end.len();
    format!(
        "{start}{}[… {} in the middle of this file are left out by Janus: the whole file does not fit the model's context window. Tell the user if the answer may be there.]\n{end}",
        if start.ends_with('\n') { "" } else { "\n" },
        size_text(omitted),
    )
}

fn size_text(bytes: usize) -> String {
    if bytes < 1024 * 1024 {
        format!("{} KB", bytes.div_ceil(1024))
    } else {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    }
}

/// Whether a PDF can go as it is to a service that reads PDFs: OpenAI and Anthropic take
/// at most 100 pages, and each page costs as much of the window as a picture of it, so a
/// long one goes as its text, which takes far less.
fn fits_as_pdf(file: &Attachment, settings: &Settings) -> bool {
    let pages = crate::pdf::page_count(file.data.as_deref().unwrap_or_default()).unwrap_or(0);
    pages <= 100
        && pages * crate::pdf::PAGE_TOKENS <= attachment_budget(settings.context_window() as usize)
}

/// A PDF's text, as a text attachment of the same name, for services that cannot read
/// PDFs. Extracting is cached, since each request sends a chat's attachments again.
fn pdf_as_text(file: &Attachment, limit: usize) -> Result<Attachment, String> {
    type Cache = Vec<((String, u64, usize), Result<Arc<[u8]>, Problem>)>;
    static CACHE: Mutex<Cache> = Mutex::new(Vec::new());
    let key = (file.id.clone(), file.byte_len, limit);
    // The most recently used come last.
    let cached = CACHE.lock().ok().and_then(|mut cache| {
        let at = cache.iter().position(|(entry, _)| *entry == key)?;
        let entry = cache.remove(at);
        let text = entry.1.clone();
        cache.push(entry);
        Some(text)
    });
    let text = cached.unwrap_or_else(|| {
        let text = crate::pdf::text(file.data.as_deref().unwrap_or_default(), limit).map(|text| {
            Arc::from(
                format!(
                    "(Text taken from the PDF by Janus, which sends it in place of the file: \
                     pictures, scanned pages and layout are not included.)\n\n{text}"
                )
                .into_bytes(),
            )
        });
        if let Ok(mut cache) = CACHE.lock()
            && !key.0.is_empty()
        {
            if cache.len() >= 16 {
                drop(cache.remove(0));
            }
            cache.push((key, text.clone()));
        }
        text
    });
    match text {
        Ok(text) => Ok(text_attachment(file, text)),
        Err(problem) => Err(match problem {
            Problem::NotPdf => tf!("“{}”不是有效的 PDF", "{} is not a valid PDF", file.name),
            Problem::Encrypted => tf!(
                "“{}”需要密码才能打开（或用了 Janus 不支持的保护方式），当前模型服务不能直接读取 PDF，Janus 也无法取出其中的文字；可以输入密码打开后打印为新的 PDF 再添加",
                "{} needs a password to open (or is protected in a way Janus does not support): the current model service cannot read PDFs, and Janus cannot take the text out of it; open it with its password, print it to a new PDF and add that",
                file.name
            ),
            Problem::NoText => tf!(
                "“{}”没有可提取的文字（可能是扫描件），当前模型服务也不能直接读取 PDF；可以换用能读取 PDF 或图片的模型",
                "{} has no text to take out (it may be a scan), and the current model service cannot read PDFs; try a model that reads PDFs or images",
                file.name
            ),
            Problem::Unmapped => tf!(
                "“{}”里的文字用的字体没有说明每个字是什么，Janus 无法取出，当前模型服务也不能直接读取 PDF；可以换用能读取 PDF 或图片的模型",
                "{} draws its text with fonts that do not say which characters they are, so Janus cannot take it out, and the current model service cannot read PDFs; try a model that reads PDFs or images",
                file.name
            ),
        }),
    }
}

/// The text a prepared attachment holds, as an earlier request's file is kept for
/// `recall`: a text file's, or a PDF's sent as a file, taken out here. None for pictures.
pub(crate) fn text_of(file: &Attachment) -> Option<String> {
    if let Some(text) = file.text() {
        return Some(text.to_owned());
    }
    if !file.is_pdf() || file.data.is_none() {
        return None;
    }
    pdf_as_text(file, MAX_TEXT_BYTES)
        .ok()
        .and_then(|text| text.text().map(str::to_owned))
}

fn text_attachment(file: &Attachment, text: impl Into<Arc<[u8]>>) -> Attachment {
    let text = text.into();
    Attachment {
        media_type: "text/plain".into(),
        byte_len: text.len() as u64,
        data: Some(text),
        path: None,
        ..file.clone()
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
