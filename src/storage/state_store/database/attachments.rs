use super::{decode, error, json};
use crate::{
    domain::{Chat, attachment::Attachment},
    storage::attachments::Repository,
};
use rusqlite::{Transaction, params};
use std::{io, path::Path};

pub(super) fn save(
    transaction: &Transaction<'_>,
    chat: u64,
    message: i64,
    attachments: &[Attachment],
) -> io::Result<()> {
    for (position, attachment) in attachments.iter().enumerate() {
        transaction.execute("INSERT INTO attachments VALUES(?1,?2,?3,?4) ON CONFLICT(chat,message,position) DO UPDATE SET metadata=excluded.metadata WHERE metadata IS NOT excluded.metadata", params![chat, message, position, json(attachment)?]).map_err(error)?;
    }
    transaction
        .execute(
            "DELETE FROM attachments WHERE chat=?1 AND message=?2 AND position>=?3",
            params![chat, message, attachments.len()],
        )
        .map_err(error)?;
    Ok(())
}

pub(super) fn load(transaction: &Transaction<'_>, chat: &mut Chat, path: &Path) -> io::Result<()> {
    let repository = Repository::new(path);
    let mut statement = transaction
        .prepare("SELECT message,metadata FROM attachments WHERE chat=?1 ORDER BY message,position")
        .map_err(error)?;
    let mut rows = statement.query([chat.id]).map_err(error)?;
    while let Some(row) = rows.next().map_err(error)? {
        let position: i64 = row.get(0).map_err(error)?;
        let mut attachment: Attachment = decode(&row.get::<_, String>(1).map_err(error)?)?;
        // One that names no file of ours, as a hand-made backup may hold, is shown as no
        // longer available rather than keeping the whole history from opening.
        if repository.bind(&mut attachment).is_err() {
            attachment.path = None;
            attachment.data = None;
        }
        if position == -1 {
            chat.draft_attachments.push(attachment);
        } else if let Some(message) = usize::try_from(position)
            .ok()
            .and_then(|i| chat.messages.get_mut(i))
        {
            message.attachments.push(attachment);
        }
    }
    Ok(())
}

/// Whether a file in the attachment directory is named like one Janus keeps there.
pub(in crate::storage::state_store) fn attachment_file(name: &str) -> bool {
    name.len() == 48 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Delete files in the attachment directory that no attachment row refers to: those of
/// deleted chats, removed drafts and replaced messages. Runs only at startup, under the
/// data directory's single-instance lock, so no file being added can be mistaken for an
/// orphan. Only regular files named like attachment ids are considered. Returns how
/// many were removed.
pub(super) fn sweep(connection: &rusqlite::Connection, path: &Path) -> io::Result<usize> {
    let mut referenced = std::collections::HashSet::new();
    let mut statement = connection
        .prepare("SELECT metadata FROM attachments")
        .map_err(error)?;
    let mut rows = statement.query([]).map_err(error)?;
    while let Some(row) = rows.next().map_err(error)? {
        let metadata: serde_json::Value = decode(&row.get::<_, String>(0).map_err(error)?)?;
        if let Some(id) = metadata["id"].as_str() {
            referenced.insert(id.to_owned());
        }
    }
    let directory = path.with_file_name("attachments");
    let entries = match std::fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    let mut removed = 0;
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if attachment_file(name) && entry.file_type()?.is_file() && !referenced.contains(name) {
            std::fs::remove_file(entry.path())?;
            removed += 1;
        }
    }
    Ok(removed)
}
