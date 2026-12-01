use crate::domain::{Message, Settings, attachment::Attachment};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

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
    let mut has_pdf = false;
    for files in groups {
        crate::storage::attachments::check_count(&[], files)?;
        for file in files {
            crate::storage::attachments::hydrate(file)?;
            has_pdf |= file.is_pdf();
        }
    }
    super::super::codec::Codec::new(settings)?.validate_attachments(has_pdf)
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
