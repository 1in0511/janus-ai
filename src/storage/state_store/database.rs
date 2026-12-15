use super::Batch;
use crate::domain::{Chat, SavedState, execution::Trace};
use rusqlite::{Connection, OpenFlags, params};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

mod attachments;
mod commands;
mod context;
mod versions;

pub(super) const VERSION: i64 = 10;

const SCHEMA: &str = "
CREATE TABLE app (id INTEGER PRIMARY KEY CHECK(id=1), settings TEXT NOT NULL, selected INTEGER, sidebar INTEGER NOT NULL);
CREATE TABLE chats (id INTEGER PRIMARY KEY, ordinal INTEGER NOT NULL, title TEXT NOT NULL, updated_at INTEGER NOT NULL, draft TEXT NOT NULL, workspace TEXT, pinned INTEGER NOT NULL DEFAULT 0, title_generated INTEGER NOT NULL DEFAULT 0, instructions TEXT NOT NULL DEFAULT '');
CREATE TABLE messages (chat INTEGER NOT NULL REFERENCES chats(id) ON DELETE CASCADE, position INTEGER NOT NULL, role TEXT NOT NULL, content TEXT NOT NULL, reasoning TEXT, PRIMARY KEY(chat, position));
CREATE TABLE traces (chat INTEGER NOT NULL REFERENCES chats(id) ON DELETE CASCADE, position INTEGER NOT NULL, message INTEGER NOT NULL, request INTEGER NOT NULL, PRIMARY KEY(chat, position));
CREATE TABLE steps (chat INTEGER NOT NULL, trace INTEGER NOT NULL, position INTEGER NOT NULL, payload TEXT NOT NULL, PRIMARY KEY(chat, trace, position), FOREIGN KEY(chat, trace) REFERENCES traces(chat, position) ON DELETE CASCADE);
CREATE TABLE context_usage (chat INTEGER PRIMARY KEY REFERENCES chats(id) ON DELETE CASCADE, payload TEXT NOT NULL);
CREATE TABLE attachments (chat INTEGER NOT NULL REFERENCES chats(id) ON DELETE CASCADE, message INTEGER NOT NULL, position INTEGER NOT NULL, metadata TEXT NOT NULL, PRIMARY KEY(chat,message,position));
CREATE TABLE message_commands (chat INTEGER NOT NULL, position INTEGER NOT NULL, payload TEXT NOT NULL, PRIMARY KEY(chat, position), FOREIGN KEY(chat, position) REFERENCES messages(chat, position) ON DELETE CASCADE);
CREATE TABLE reply_versions (chat INTEGER NOT NULL, position INTEGER NOT NULL, payload TEXT NOT NULL, PRIMARY KEY(chat, position), FOREIGN KEY(chat, position) REFERENCES messages(chat, position) ON DELETE CASCADE);
PRAGMA user_version=10;";

/// Brings data saved by an earlier version up to [`VERSION`], all at once or not at all.
const MIGRATIONS: &[(i64, &str)] = &[
    (
        6,
        "ALTER TABLE chats ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0; PRAGMA user_version=7;",
    ),
    (
        7,
        "ALTER TABLE chats ADD COLUMN title_generated INTEGER NOT NULL DEFAULT 0; PRAGMA user_version=8;",
    ),
    (
        8,
        "ALTER TABLE chats ADD COLUMN instructions TEXT NOT NULL DEFAULT ''; PRAGMA user_version=9;",
    ),
    (
        9,
        "CREATE TABLE reply_versions (chat INTEGER NOT NULL, position INTEGER NOT NULL, payload TEXT NOT NULL, PRIMARY KEY(chat, position), FOREIGN KEY(chat, position) REFERENCES messages(chat, position) ON DELETE CASCADE); PRAGMA user_version=10;",
    ),
];

fn error(e: impl std::error::Error + Send + Sync + 'static) -> io::Error {
    use rusqlite::ErrorCode::*;
    // A file another program holds, or one that cannot be opened, read or written now,
    // is not a damaged one: setting it aside would only hide the history.
    let code = (&e as &(dyn std::error::Error + 'static))
        .downcast_ref::<rusqlite::Error>()
        .and_then(rusqlite::Error::sqlite_error_code);
    let kind = match code {
        Some(
            DatabaseBusy | DatabaseLocked | CannotOpen | SystemIoFailure | PermissionDenied
            | ReadOnly | DiskFull,
        ) => io::ErrorKind::ResourceBusy,
        _ => io::ErrorKind::Other,
    };
    io::Error::new(kind, e)
}
fn json<T: serde::Serialize>(value: &T) -> io::Result<String> {
    serde_json::to_string(value).map_err(error)
}
fn decode<T: serde::de::DeserializeOwned>(value: &str) -> io::Result<T> {
    serde_json::from_str(value).map_err(|e| {
        // A provider, tool icon or other kind a newer Janus added, in a file of the same
        // version: the file is fine, and setting it aside would only hide it.
        if e.to_string().starts_with("unknown variant") {
            return io::Error::new(
                io::ErrorKind::Unsupported,
                tf!(
                    "数据由更新版本的 Janus 写入，这个版本读不了（{e}），请升级 Janus 后再打开",
                    "The data was written by a newer version of Janus, which this one cannot read ({e}). Upgrade Janus to open it."
                ),
            );
        }
        error(e)
    })
}

fn open(path: &Path, create: bool) -> io::Result<Connection> {
    if create {
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("invalid storage path"))?;
        let made = !parent.exists();
        fs::create_dir_all(parent)?;
        // Kept to you, where the file system can say so: a folder named by
        // JANUS_DATA_DIR that Janus did not make keeps its own permissions, and a drive
        // that takes none (FAT, exFAT) still saves.
        #[cfg(unix)]
        {
            use std::os::unix::{fs::OpenOptionsExt, fs::PermissionsExt};
            if made {
                let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
            }
            fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .open(path)?;
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
        #[cfg(not(unix))]
        let _ = made;
    }
    // Reading opens read-write without create: a save interrupted by a crash or a
    // failed write leaves a hot rollback journal, which only a writable connection may
    // roll back. A read-only connection refuses the whole file instead. SQLite still
    // falls back to read-only when the file itself cannot be written.
    let flags = if create {
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    };
    let mut connection = Connection::open_with_flags(path, flags).map_err(error)?;
    connection
        .busy_timeout(Duration::from_secs(2))
        .map_err(error)?;
    connection
        // On macOS a plain fsync leaves writes in the drive's cache; a power cut could
        // lose a save that said it was done, or the file.
        .execute_batch("PRAGMA foreign_keys=ON; PRAGMA secure_delete=ON; PRAGMA fullfsync=ON;")
        .map_err(error)?;
    let mut version: i64 = connection
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(error)?;
    let migratable = MIGRATIONS.iter().position(|(from, _)| *from == version);
    if let Some(first) = migratable {
        // The file as the earlier Janus left it, which only that version can open again.
        let before = path
            .with_file_name("backups")
            .join(format!("before-upgrade-v{version}.sqlite3"));
        let size = fs::metadata(path).map_or(0, |file| file.len());
        let room = path.parent().and_then(crate::platform::disk::available);
        if !before.exists()
            && size <= super::MAX_BACKUP_BYTES
            && super::room_for_backup(size, room)
            && let Err(failure) = copy(&connection, &before)
        {
            eprintln!("Janus backup: {failure}");
        }
        let migrated = connection.transaction().and_then(|transaction| {
            for (_, migration) in &MIGRATIONS[first..] {
                transaction.execute_batch(migration)?;
            }
            transaction.commit()
        });
        match migrated {
            Ok(()) => version = VERSION,
            // A file that cannot be written now (read-only, or locked by another
            // program) is still read as it is; saving reports the problem instead.
            Err(_) if !create => return Ok(connection),
            Err(e) => return Err(error(e)),
        }
    }
    // Told apart from a damaged file: setting it aside would only hide it until the upgrade.
    if version > VERSION {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            tf!(
                "数据由更新版本的 Janus 创建（数据版本 {version}），请升级 Janus 后再打开",
                "The data was created by a newer version of Janus (data version {version}). Upgrade Janus to open it."
            ),
        ));
    }
    if !(version == VERSION || create && version == 0) {
        return Err(io::Error::other(tf!(
            "无法识别的数据版本 {version}",
            "Unrecognized data version {version}"
        )));
    }
    Ok(connection)
}

/// Writes a consistent copy of the database to `target`, then keeps the `keep` newest
/// daily copies in its folder. The copy holds the API keys too, so it is kept to the
/// user like the database.
pub(super) fn back_up(path: &Path, target: &Path, keep: usize) -> io::Result<()> {
    let connection =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(error)?;
    connection
        .busy_timeout(Duration::from_secs(5))
        .map_err(error)?;
    copy(&connection, target)?;
    drop(connection);
    let directory = target
        .parent()
        .ok_or_else(|| io::Error::other("invalid backup path"))?;
    for file in fs::read_dir(directory)?.filter_map(|entry| entry.ok().map(|entry| entry.path())) {
        let name = file.file_name().and_then(|name| name.to_str());
        // A copy an earlier day's Janus was stopped in the middle of.
        if name.is_some_and(|name| name.starts_with("state-") && name.ends_with(".partial")) {
            let _ = fs::remove_file(file);
        }
    }
    let (copies, empty): (Vec<_>, Vec<_>) = daily_copies(directory)
        .into_iter()
        .partition(|(_, bytes)| *bytes > 0);
    for (old, _) in empty.iter().chain(copies.iter().rev().skip(keep)) {
        let _ = fs::remove_file(old);
    }
    Ok(())
}

/// The daily copies in `directory` and their sizes, oldest first by when they were
/// written: the day in their names is the clock's, which may have been set wrong.
pub(super) fn daily_copies(directory: &Path) -> Vec<(PathBuf, u64)> {
    let Ok(entries) = fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut copies: Vec<_> = entries
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with("state-") && name.ends_with(".sqlite3"))
        })
        .filter_map(|entry| {
            let metadata = entry.metadata().ok().filter(fs::Metadata::is_file)?;
            Some((metadata.modified().ok(), entry.path(), metadata.len()))
        })
        .collect();
    copies.sort();
    copies
        .into_iter()
        .map(|(_, path, bytes)| (path, bytes))
        .collect()
}

/// Writes a consistent copy of the database `connection` reads to `target`, by way of
/// a file beside it so that a copy cut short never takes the name.
fn copy(connection: &Connection, target: &Path) -> io::Result<()> {
    let directory = target
        .parent()
        .ok_or_else(|| io::Error::other("invalid backup path"))?;
    if !directory.exists() {
        fs::create_dir_all(directory)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(directory, fs::Permissions::from_mode(0o700));
        }
    }
    let partial = target.with_extension("partial");
    let _ = fs::remove_file(&partial);
    if let Err(failure) = connection.execute("VACUUM INTO ?1", [partial.to_string_lossy()]) {
        let _ = fs::remove_file(&partial);
        return Err(error(failure));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&partial, fs::Permissions::from_mode(0o600));
    }
    // SQLite does not flush what VACUUM INTO writes; a power cut could otherwise leave
    // a copy under its final name that is empty, and the day's copy is never made again.
    // Windows flushes only through a handle that may write.
    let flushed = fs::OpenOptions::new()
        .write(true)
        .open(&partial)
        .and_then(|file| file.sync_all());
    if let Err(failure) = flushed {
        let _ = fs::remove_file(&partial);
        return Err(failure);
    }
    fs::rename(&partial, target)?;
    #[cfg(unix)]
    let _ = fs::File::open(directory).and_then(|folder| folder.sync_all());
    Ok(())
}

pub(super) fn save(path: &Path, batch: &Batch) -> io::Result<()> {
    let mut connection = open(path, true)?;
    let transaction = connection.transaction().map_err(error)?;
    let version: i64 = transaction
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(error)?;
    if version == 0 {
        // The file went away after chats were saved to it (moved, cleaned up, replaced
        // by a sync tool): only what changed since would go into a new one. Failing
        // makes the next save write everything.
        if !batch.full {
            return Err(io::Error::other(t!(
                "保存的数据文件不见了，将重新完整保存",
                "The saved data file is gone; everything will be saved again"
            )));
        }
        transaction.execute_batch(SCHEMA).map_err(error)?;
    }
    transaction.execute("INSERT INTO app VALUES(1,?1,?2,?3) ON CONFLICT(id) DO UPDATE SET settings=excluded.settings, selected=excluded.selected, sidebar=excluded.sidebar WHERE settings IS NOT excluded.settings OR selected IS NOT excluded.selected OR sidebar IS NOT excluded.sidebar",
        params![json(&batch.settings)?, batch.selected, batch.sidebar_open]).map_err(error)?;
    transaction
        .execute_batch("CREATE TEMP TABLE retained (id INTEGER PRIMARY KEY);")
        .map_err(error)?;
    for (ordinal, id) in batch.ids.iter().enumerate() {
        transaction
            .execute("INSERT INTO retained VALUES(?1)", [id])
            .map_err(error)?;
        transaction
            .execute(
                "UPDATE chats SET ordinal=?2 WHERE id=?1 AND ordinal<>?2",
                params![id, ordinal],
            )
            .map_err(error)?;
    }
    transaction
        .execute(
            "DELETE FROM chats WHERE id NOT IN (SELECT id FROM retained)",
            [],
        )
        .map_err(error)?;
    for update in &batch.chats {
        let chat = &update.metadata;
        let ordinal = batch.ids.iter().position(|id| *id == chat.id).unwrap();
        transaction.execute("INSERT INTO chats(id,ordinal,title,updated_at,draft,workspace,pinned,title_generated,instructions) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9) ON CONFLICT(id) DO UPDATE SET ordinal=excluded.ordinal,title=excluded.title,updated_at=excluded.updated_at,draft=excluded.draft,workspace=excluded.workspace,pinned=excluded.pinned,title_generated=excluded.title_generated,instructions=excluded.instructions WHERE ordinal IS NOT excluded.ordinal OR title IS NOT excluded.title OR updated_at IS NOT excluded.updated_at OR draft IS NOT excluded.draft OR workspace IS NOT excluded.workspace OR pinned IS NOT excluded.pinned OR title_generated IS NOT excluded.title_generated OR instructions IS NOT excluded.instructions",
            params![chat.id, ordinal, chat.title, chat.updated_at, chat.draft, chat.workspace.as_ref().map(|path| json(&path.to_string_lossy())).transpose()?, chat.pinned, chat.title_generated, chat.instructions]).map_err(error)?;
        context::save(&transaction, chat)?;
        attachments::save(&transaction, chat.id, -1, &chat.draft_attachments)?;
        for (position, message) in &update.messages {
            attachments::save(
                &transaction,
                chat.id,
                *position as i64,
                &message.attachments,
            )?;
            transaction.execute("INSERT INTO messages VALUES(?1,?2,?3,?4,?5) ON CONFLICT(chat,position) DO UPDATE SET role=excluded.role, content=excluded.content, reasoning=excluded.reasoning WHERE role IS NOT excluded.role OR content IS NOT excluded.content OR reasoning IS NOT excluded.reasoning",
                params![chat.id, position, json(&message.role)?, message.content, message.reasoning_content]).map_err(error)?;
        }
        commands::save(&transaction, chat.id, &update.commands)?;
        versions::save(&transaction, chat.id, &update.versions)?;
        transaction
            .execute(
                "DELETE FROM messages WHERE chat=?1 AND position>=?2",
                params![chat.id, update.message_count],
            )
            .map_err(error)?;
        transaction
            .execute(
                "DELETE FROM attachments WHERE chat=?1 AND message>=?2",
                params![chat.id, update.message_count],
            )
            .map_err(error)?;
        for trace in &update.traces {
            let position = trace.position;
            transaction.execute("INSERT INTO traces VALUES(?1,?2,?3,?4) ON CONFLICT(chat,position) DO UPDATE SET message=excluded.message, request=excluded.request WHERE message IS NOT excluded.message OR request IS NOT excluded.request",
                params![chat.id, position, trace.message, trace.request]).map_err(error)?;
            for (index, step) in &trace.steps {
                transaction.execute("INSERT INTO steps VALUES(?1,?2,?3,?4) ON CONFLICT(chat,trace,position) DO UPDATE SET payload=excluded.payload WHERE payload IS NOT excluded.payload",
                    params![chat.id, position, index, json(step)?]).map_err(error)?;
            }
            transaction
                .execute(
                    "DELETE FROM steps WHERE chat=?1 AND trace=?2 AND position>=?3",
                    params![chat.id, position, trace.step_count],
                )
                .map_err(error)?;
        }
        transaction
            .execute(
                "DELETE FROM traces WHERE chat=?1 AND position>=?2",
                params![chat.id, update.trace_count],
            )
            .map_err(error)?;
    }
    transaction.commit().map_err(error)?;
    note_stamp(path, &batch.stamp);
    Ok(())
}

/// A stamp no file has.
pub(super) const UNKNOWN: u64 = u64::MAX;

/// The change counter SQLite keeps in the file's header, which each write that
/// changes it moves on, or [`UNKNOWN`].
pub(super) fn stamp(path: &Path) -> u64 {
    use std::io::{Read, Seek};
    let mut counter = [0; 4];
    fs::File::open(path)
        .and_then(|mut file| {
            file.seek(io::SeekFrom::Start(24))?;
            file.read_exact(&mut counter)
        })
        .map_or(UNKNOWN, |()| u64::from(u32::from_be_bytes(counter)))
}

/// Keep the stamp of the file at `path`, as this store has just left it.
pub(super) fn note_stamp(path: &Path, kept: &std::sync::atomic::AtomicU64) {
    kept.store(stamp(path), std::sync::atomic::Ordering::SeqCst);
}

pub(super) use attachments::attachment_file;

/// Remove attachment files that no saved chat refers to any more.
pub(super) fn sweep_attachments(path: &Path) -> io::Result<usize> {
    if blank(path)? {
        return Ok(0);
    }
    attachments::sweep(&open(path, false)?, path)
}

/// Whether the file holds no data at all: a first save that failed or was cut short
/// leaves the file it created empty, which is no saved state rather than an unreadable
/// one. Opening rolls back what such a save left half-written.
pub(super) fn blank(path: &Path) -> io::Result<bool> {
    if fs::metadata(path)?.len() == 0 {
        return Ok(true);
    }
    let connection =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(error)?;
    connection
        .busy_timeout(Duration::from_secs(2))
        .map_err(error)?;
    let version: i64 = connection
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(error)?;
    let tables: i64 = connection
        .query_row("SELECT count(*) FROM sqlite_master", [], |row| row.get(0))
        .map_err(error)?;
    Ok(version == 0 && tables == 0)
}

pub(super) fn load(path: &Path) -> io::Result<SavedState> {
    if blank(path)? {
        return Ok(SavedState::default());
    }
    let mut connection = open(path, false)?;
    let transaction = connection.transaction().map_err(error)?;
    let (settings, selected, sidebar_open): (String, Option<u64>, bool) = transaction
        .query_row(
            "SELECT settings,selected,sidebar FROM app WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(error)?;
    let mut state = SavedState {
        settings: decode(&settings)?,
        selected,
        sidebar_open,
        chats: Vec::new(),
    };
    // Data that could not be brought up to date has no pins, suggested titles or chat
    // instructions yet.
    let version: i64 = transaction
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(error)?;
    let mut statement = transaction
        .prepare(match version {
            ..7 => "SELECT id,title,updated_at,draft,workspace,0,0,'' FROM chats ORDER BY ordinal",
            7 => "SELECT id,title,updated_at,draft,workspace,pinned,0,'' FROM chats ORDER BY ordinal",
            8 => {
                "SELECT id,title,updated_at,draft,workspace,pinned,title_generated,'' FROM chats ORDER BY ordinal"
            }
            _ => {
                "SELECT id,title,updated_at,draft,workspace,pinned,title_generated,instructions FROM chats ORDER BY ordinal"
            }
        })
        .map_err(error)?;
    let mut rows = statement.query([]).map_err(error)?;
    while let Some(row) = rows.next().map_err(error)? {
        let mut chat = Chat::new(row.get(0).map_err(error)?);
        chat.title = row.get(1).map_err(error)?;
        chat.updated_at = row.get(2).map_err(error)?;
        chat.draft = row.get(3).map_err(error)?;
        chat.workspace = row
            .get::<_, Option<String>>(4)
            .map_err(error)?
            .as_deref()
            .map(decode)
            .transpose()?;
        chat.pinned = row.get(5).map_err(error)?;
        chat.title_generated = row.get(6).map_err(error)?;
        chat.instructions = row.get(7).map_err(error)?;
        context::load(&transaction, &mut chat)?;
        let mut messages = transaction
            .prepare("SELECT role,content,reasoning FROM messages WHERE chat=?1 ORDER BY position")
            .map_err(error)?;
        let mut message_rows = messages.query([chat.id]).map_err(error)?;
        while let Some(row) = message_rows.next().map_err(error)? {
            chat.messages.push(crate::domain::Message {
                replay: None,
                attachments: Vec::new(),
                role: decode(&row.get::<_, String>(0).map_err(error)?)?,
                content: row.get(1).map_err(error)?,
                reasoning_content: row.get(2).map_err(error)?,
            });
        }
        commands::load(&transaction, &mut chat)?;
        // A file read as it is, which could not be brought up to date, has none.
        if version >= 10 {
            versions::load(&transaction, &mut chat)?;
        }
        attachments::load(&transaction, &mut chat, path)?;
        let mut traces = transaction
            .prepare("SELECT position,message,request FROM traces WHERE chat=?1 ORDER BY position")
            .map_err(error)?;
        let mut trace_rows = traces.query([chat.id]).map_err(error)?;
        while let Some(row) = trace_rows.next().map_err(error)? {
            let position: usize = row.get(0).map_err(error)?;
            let mut trace = Trace {
                message: row.get(1).map_err(error)?,
                request: row.get(2).map_err(error)?,
                steps: Vec::new(),
            };
            let mut steps = transaction
                .prepare("SELECT payload FROM steps WHERE chat=?1 AND trace=?2 ORDER BY position")
                .map_err(error)?;
            let entries = steps
                .query_map(params![chat.id, position], |r| r.get::<_, String>(0))
                .map_err(error)?;
            for entry in entries {
                trace.steps.push(decode(&entry.map_err(error)?)?);
            }
            chat.traces.push(trace);
        }
        state.chats.push(chat);
    }
    Ok(state)
}
