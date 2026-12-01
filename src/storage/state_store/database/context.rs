use super::{Chat, decode, error, json};
use rusqlite::{OptionalExtension, Transaction, params};
use std::io;

pub(super) fn save(transaction: &Transaction<'_>, chat: &Chat) -> io::Result<()> {
    if let Some(usage) = &chat.context_usage {
        transaction.execute("INSERT INTO context_usage VALUES(?1,?2) ON CONFLICT(chat) DO UPDATE SET payload=excluded.payload WHERE payload IS NOT excluded.payload",
            params![chat.id, json(usage)?]).map_err(error)?;
    } else {
        transaction
            .execute("DELETE FROM context_usage WHERE chat=?1", [chat.id])
            .map_err(error)?;
    }
    Ok(())
}

pub(super) fn load(transaction: &Transaction<'_>, chat: &mut Chat) -> io::Result<()> {
    chat.context_usage = transaction
        .query_row(
            "SELECT payload FROM context_usage WHERE chat=?1",
            [chat.id],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(error)?
        .as_deref()
        .map(decode)
        .transpose()?;
    Ok(())
}
