use super::{decode, error, json};
use crate::domain::{Chat, CommandInvocation};
use rusqlite::{Transaction, params};
use std::io;

pub(super) fn save(
    transaction: &Transaction<'_>,
    chat: u64,
    updates: &[(usize, Option<CommandInvocation>)],
) -> io::Result<()> {
    for (position, command) in updates {
        if let Some(command) = command {
            transaction.execute("INSERT INTO message_commands VALUES(?1,?2,?3) ON CONFLICT(chat,position) DO UPDATE SET payload=excluded.payload WHERE payload IS NOT excluded.payload",
                params![chat, position, json(command)?]).map_err(error)?;
        } else {
            transaction
                .execute(
                    "DELETE FROM message_commands WHERE chat=?1 AND position=?2",
                    params![chat, position],
                )
                .map_err(error)?;
        }
    }
    Ok(())
}

pub(super) fn load(transaction: &Transaction<'_>, chat: &mut Chat) -> io::Result<()> {
    let mut statement = transaction
        .prepare("SELECT position,payload FROM message_commands WHERE chat=?1 ORDER BY position")
        .map_err(error)?;
    let mut rows = statement.query([chat.id]).map_err(error)?;
    while let Some(row) = rows.next().map_err(error)? {
        let position: usize = row.get(0).map_err(error)?;
        let command = decode(&row.get::<_, String>(1).map_err(error)?)?;
        chat.commands.insert(position, command);
    }
    Ok(())
}
