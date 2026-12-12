//! Earlier replies to a message, stored beside it like its command.
use super::{decode, error, json};
use crate::domain::{Chat, ReplyVersions};
use rusqlite::{Transaction, params};
use std::io;

pub(super) fn save(
    transaction: &Transaction<'_>,
    chat: u64,
    updates: &[(usize, Option<ReplyVersions>)],
) -> io::Result<()> {
    for (position, versions) in updates {
        if let Some(versions) = versions {
            transaction.execute("INSERT INTO reply_versions VALUES(?1,?2,?3) ON CONFLICT(chat,position) DO UPDATE SET payload=excluded.payload WHERE payload IS NOT excluded.payload",
                params![chat, position, json(versions)?]).map_err(error)?;
        } else {
            transaction
                .execute(
                    "DELETE FROM reply_versions WHERE chat=?1 AND position=?2",
                    params![chat, position],
                )
                .map_err(error)?;
        }
    }
    Ok(())
}

pub(super) fn load(transaction: &Transaction<'_>, chat: &mut Chat) -> io::Result<()> {
    let mut statement = transaction
        .prepare("SELECT position,payload FROM reply_versions WHERE chat=?1 ORDER BY position")
        .map_err(error)?;
    let mut rows = statement.query([chat.id]).map_err(error)?;
    while let Some(row) = rows.next().map_err(error)? {
        let position: usize = row.get(0).map_err(error)?;
        let versions = decode(&row.get::<_, String>(1).map_err(error)?)?;
        chat.versions.insert(position, versions);
    }
    Ok(())
}
