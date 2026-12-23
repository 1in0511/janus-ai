mod database;
mod snapshot;
use snapshot::ChatUpdate;

use crate::domain::{SavedState, Settings};
use std::{
    cell::RefCell,
    collections::HashMap,
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    thread::JoinHandle,
    time::{SystemTime, UNIX_EPOCH},
};

/// Days whose copy of the database is kept in `backups/`.
const KEPT_BACKUPS: usize = 3;
/// A database larger than this is not copied each day, so the copies do not crowd the
/// disk.
const MAX_BACKUP_BYTES: u64 = 1 << 30;
/// Room a daily copy leaves free beyond as much again as the database, for saving.
const ROOM_AFTER_BACKUP: u64 = 128 << 20;

pub(crate) struct Store {
    pub path: PathBuf,
    revisions: RefCell<HashMap<u64, u64>>,
    /// The database file's change counter as this store last left it, or
    /// [`database::UNKNOWN`]: a file another program put in its place (an older copy a
    /// sync tool brought back) is not the one the saved revisions describe.
    stamp: std::sync::Arc<std::sync::atomic::AtomicU64>,
    pending: RefCell<Option<JoinHandle<io::Result<()>>>>,
    /// The day a daily copy was last started or found made, so a window left open
    /// for weeks still makes one each day it saves something.
    copied_on: RefCell<String>,
}

pub(super) struct Batch {
    settings: Settings,
    selected: Option<u64>,
    sidebar_open: bool,
    ids: Vec<u64>,
    chats: Vec<ChatUpdate>,
    /// Every chat is written whole, as into a new file: none was saved before.
    full: bool,
    stamp: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl Store {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self {
            path,
            revisions: RefCell::default(),
            stamp: std::sync::Arc::new(database::UNKNOWN.into()),
            pending: RefCell::default(),
            copied_on: RefCell::default(),
        }
    }

    pub(crate) fn default_path() -> PathBuf {
        // Tests keep away from the history of the Janus in everyday use: an app without
        // a store of its own puts pasted files and read pages beside this path.
        #[cfg(test)]
        return std::env::temp_dir()
            .join(format!("janus-test-data-{}", std::process::id()))
            .join("state.sqlite3");
        #[cfg(not(test))]
        janus::paths::data_directory().join("state.sqlite3")
    }

    /// Where commands in `workspace` keep their home and caches from one command to the
    /// next: under the user cache directory for the everyday data, and beside any other
    /// data, so that a separate data directory keeps its own.
    pub(crate) fn sandbox_directory(&self, workspace: &Path) -> PathBuf {
        self.cache("sandbox", workspace)
    }

    /// Where the snapshots taken around commands in `workspace` are kept; commands
    /// cannot write there.
    pub(crate) fn snapshot_directory(&self, workspace: &Path) -> PathBuf {
        self.snapshot_folders()
            .join(janus::paths::workspace_key(workspace))
    }

    /// The folder holding every workspace's snapshots.
    pub(crate) fn snapshot_folders(&self) -> PathBuf {
        self.cache_base().join("snapshots")
    }

    /// Where what the long commands of `chat` printed is kept whole.
    pub(crate) fn output_directory(&self, chat: u64) -> PathBuf {
        self.output_folders().join(chat.to_string())
    }

    /// The folder holding every chat's outputs, beside the history they belong to.
    pub(crate) fn output_folders(&self) -> PathBuf {
        self.path.with_file_name("outputs")
    }

    fn cache(&self, kind: &str, workspace: &Path) -> PathBuf {
        self.cache_base()
            .join(kind)
            .join(janus::paths::workspace_key(workspace))
    }

    fn cache_base(&self) -> PathBuf {
        // In tests the default store is in the temp folder, and so is what it keeps.
        if self.path == Self::default_path() && !cfg!(test) {
            janus::paths::cache_directory()
        } else {
            self.path
                .parent()
                .map_or_else(janus::paths::cache_directory, Path::to_path_buf)
        }
    }

    pub(crate) fn load(&self) -> io::Result<SavedState> {
        self.wait()?;
        // Only a database that once held something has daily copies or attachment
        // files: one gone or found empty beside them lost its data, and reading that as
        // a fresh start would sweep its attachments away on the next start and save over
        // its copies in a few days. A database too big to copy has attachments all the
        // same.
        if !self.path.try_exists()? {
            if let Some(left) = self.left_behind() {
                return Err(io::Error::other(tf!(
                    "历史记录文件不见了，但数据目录里还有{left}",
                    "The history file is missing, but the data folder still has {left}"
                )));
            }
            return Ok(SavedState::default());
        }
        if database::blank(&self.path)?
            && let Some(left) = self.left_behind()
        {
            return Err(io::Error::other(tf!(
                "历史记录文件是空的，但数据目录里还有{left}",
                "The history file is empty, but the data folder still has {left}"
            )));
        }
        let state = database::load(&self.path)?;
        // Deleting a chat or a draft attachment only drops its rows; the files go here,
        // once the saved state is known. A failure leaves files behind, never data lost.
        if let Err(error) = database::sweep_attachments(&self.path) {
            eprintln!("Janus attachments: {error}");
        }
        database::note_stamp(&self.path, &self.stamp);
        *self.revisions.borrow_mut() = state
            .chats
            .iter()
            .map(|chat| (chat.id, chat.revision()))
            .collect();
        Ok(state)
    }

    /// Move a database that could not be read into a new `unreadable-<time>` directory
    /// beside it, so saving can start over without overwriting it. The attachment
    /// files go along as hard links (copies where linking fails): the next startup
    /// deletes every attachment the new database does not refer to, and only the old
    /// one refers to these. Returns the directory.
    pub(crate) fn set_aside(&self) -> io::Result<PathBuf> {
        self.wait()?;
        let parent = self
            .path
            .parent()
            .ok_or_else(|| io::Error::other("invalid storage path"))?;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        let backup = parent.join(format!("unreadable-{stamp}"));
        fs::create_dir(&backup)?;
        match fs::read_dir(self.path.with_file_name("attachments")) {
            Ok(entries) => {
                let target = backup.join("attachments");
                fs::create_dir(&target)?;
                for entry in entries {
                    let entry = entry?;
                    if entry.file_type()?.is_file() {
                        let to = target.join(entry.file_name());
                        fs::hard_link(entry.path(), &to)
                            .or_else(|_| fs::copy(entry.path(), &to).map(|_| ()))?;
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        // The daily copies of this history go along too, as links: the copies made of
        // the new database would push the last of them out of `backups/` in a few days.
        // A file system without links keeps them only there.
        if let Ok(entries) = fs::read_dir(self.path.with_file_name("backups")) {
            let target = backup.join("backups");
            for entry in entries.flatten() {
                if entry.file_type().is_ok_and(|kind| kind.is_file()) {
                    let _ = fs::create_dir_all(&target);
                    let _ = fs::hard_link(entry.path(), target.join(entry.file_name()));
                }
            }
        }
        // A rollback journal belongs to its database: it moves first, so a new database
        // never starts beside a stale one, and comes back if the database cannot move.
        let name = self
            .path
            .file_name()
            .ok_or_else(|| io::Error::other("invalid storage path"))?;
        let with_suffix = |base: &Path, suffix: &str| {
            let mut name = OsString::from(base.as_os_str());
            name.push(suffix);
            PathBuf::from(name)
        };
        let journal = with_suffix(&self.path, "-journal");
        let moved_journal = with_suffix(&backup.join(name), "-journal");
        let journal_moved = match fs::rename(&journal, &moved_journal) {
            Ok(()) => true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(error),
        };
        match fs::rename(&self.path, backup.join(name)) {
            Ok(()) => {}
            // A history file that is gone has nothing to move; its attachments and
            // copies went aside above all the same.
            Err(error) if error.kind() == io::ErrorKind::NotFound && !self.path.try_exists()? => {}
            Err(error) => {
                if journal_moved {
                    let _ = fs::rename(&moved_journal, &journal);
                }
                return Err(error);
            }
        }
        self.revisions.borrow_mut().clear();
        Ok(backup)
    }

    /// What a history that once held something leaves beside it: daily copies, or files
    /// attached to its messages.
    fn left_behind(&self) -> Option<&'static str> {
        if self.latest_backup().is_some() {
            return Some(t!("每日副本", "daily copies"));
        }
        let attached = fs::read_dir(self.path.with_file_name("attachments"))
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| {
                database::attachment_file(&entry.file_name().to_string_lossy())
                    && entry.file_type().is_ok_and(|kind| kind.is_file())
            });
        attached.then(|| t!("消息的附件文件", "files attached to messages"))
    }

    /// The daily copy of the database in `backups/` beside it written last, if there is
    /// one that holds anything.
    pub(crate) fn latest_backup(&self) -> Option<PathBuf> {
        database::daily_copies(&self.path.with_file_name("backups"))
            .into_iter()
            .rfind(|(_, bytes)| *bytes > 0)
            .map(|(path, _)| path)
    }

    /// Puts the copy at `backup` in place of a database that could not be read, once
    /// the copy is known to open: the unreadable one is set aside first, as `set_aside`
    /// does, and nothing changes when the copy cannot be read either. Returns the
    /// folder the unreadable one went to.
    #[cfg(test)]
    pub(crate) fn restore(&self, backup: &Path) -> io::Result<PathBuf> {
        self.wait()?;
        self.try_copy(backup)?;
        self.put_copy_in_place()
    }

    /// [`Self::restore`] with the newest daily copy that opens: one the same failing
    /// disk damaged too gives way to the day before it. Returns the copy put in place.
    pub(crate) fn restore_latest(&self) -> io::Result<PathBuf> {
        self.wait()?;
        let mut refused = None;
        for (copy, bytes) in database::daily_copies(&self.path.with_file_name("backups"))
            .into_iter()
            .rev()
        {
            if bytes == 0 {
                continue;
            }
            match self.try_copy(&copy) {
                Ok(()) => return self.put_copy_in_place().map(|_| copy),
                Err(error) => {
                    refused.get_or_insert(error);
                }
            }
        }
        Err(refused.unwrap_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                t!("没有可用的副本", "There is no copy to restore"),
            )
        }))
    }

    fn trial_path(&self) -> PathBuf {
        self.path.with_extension("restoring")
    }

    fn discard_trial(&self) {
        let trial = self.trial_path();
        let _ = fs::remove_file(&trial);
        let mut journal = OsString::from(trial.as_os_str());
        journal.push("-journal");
        let _ = fs::remove_file(journal);
    }

    /// Copies `backup` beside the database and opens it there; nothing is left
    /// behind when it cannot be read.
    fn try_copy(&self, backup: &Path) -> io::Result<()> {
        let trial = self.trial_path();
        self.discard_trial();
        let placed = fs::copy(backup, &trial).and_then(|bytes| {
            // An empty file reads as no history at all, which would replace the damaged
            // one with nothing.
            if bytes == 0 {
                return Err(io::Error::other(t!("这份副本是空的", "The copy is empty")));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&trial, fs::Permissions::from_mode(0o600))?;
            }
            // On disk before it takes the history's name: a power cut soon after could
            // otherwise leave an empty file there, which reads as no history at all.
            // Windows flushes only through a handle that may write.
            fs::OpenOptions::new()
                .write(true)
                .open(&trial)
                .and_then(|file| file.sync_all())?;
            database::load(&trial).map(|_| ())
        });
        if placed.is_err() {
            self.discard_trial();
        }
        placed
    }

    /// Sets the unreadable database aside and gives the copy [`Self::try_copy`] made
    /// its name. Returns the folder the unreadable one went to.
    fn put_copy_in_place(&self) -> io::Result<PathBuf> {
        let aside = match self.set_aside() {
            Ok(aside) => aside,
            Err(error) => {
                self.discard_trial();
                return Err(error);
            }
        };
        if let Err(error) = fs::rename(self.trial_path(), &self.path) {
            // Put the damaged file back, with the journal that may roll back what a
            // save cut short left in it, so the notice and its buttons still apply.
            if let Some(name) = self.path.file_name() {
                let _ = fs::rename(aside.join(name), &self.path);
                let mut journal = name.to_os_string();
                journal.push("-journal");
                let _ = fs::rename(aside.join(&journal), self.path.with_file_name(&journal));
            }
            self.discard_trial();
            return Err(error);
        }
        #[cfg(unix)]
        if let Some(folder) = self.path.parent() {
            let _ = fs::File::open(folder).and_then(|folder| folder.sync_all());
        }
        Ok(aside)
    }

    /// Starts a copy of the database for today in `backups/` beside it, unless one is
    /// there already, and keeps the newest few: a file that a failing disk or a bad
    /// upgrade damaged can be replaced by an earlier day's. It runs as the store's
    /// background work, so a save waits for it instead of for a lock, and a copy that
    /// fails never counts as a failed save. Attachments are not copied.
    pub(crate) fn back_up(&self) {
        if self.pending.borrow().is_some() {
            return;
        }
        *self.copied_on.borrow_mut() = crate::domain::date::today();
        let Some(target) = self.backup_target() else {
            return;
        };
        let path = self.path.clone();
        *self.pending.borrow_mut() = Some(std::thread::spawn(move || {
            if let Err(error) = database::back_up(&path, &target, KEPT_BACKUPS) {
                eprintln!("Janus backup: {error}");
            }
            Ok(())
        }));
    }

    /// [`Self::back_up`] once the day has changed since it last ran, as after a save
    /// of a window left open overnight.
    pub(crate) fn back_up_on_a_new_day(&self) {
        if *self.copied_on.borrow() != crate::domain::date::today() {
            self.back_up();
        }
    }

    fn backup_target(&self) -> Option<PathBuf> {
        let size = fs::metadata(&self.path).ok()?.len();
        if size == 0 || size > MAX_BACKUP_BYTES {
            return None;
        }
        // On a disk nearly full, the copy would take the room the next saves need.
        let room = crate::platform::disk::available(self.path.parent()?);
        if !room_for_backup(size, room) {
            return None;
        }
        let target = self
            .path
            .parent()?
            .join("backups")
            .join(format!("state-{}.sqlite3", crate::domain::date::today()));
        (!target.exists()).then_some(target)
    }

    fn batch(&self, state: &SavedState) -> Batch {
        let mut revisions = self.revisions.borrow_mut();
        // Another file put in this one's place, as an older copy a sync tool or a
        // restore brought back, or one changed by another program, does not hold the
        // rows the saved revisions describe: everything is written again.
        let kept = self.stamp.load(std::sync::atomic::Ordering::SeqCst);
        if kept != database::UNKNOWN && database::stamp(&self.path) != kept {
            revisions.clear();
        }
        let ids: std::collections::HashSet<_> = state.chats.iter().map(|chat| chat.id).collect();
        revisions.retain(|id, _| ids.contains(id));
        let full = revisions.is_empty();
        let mut chats = Vec::new();
        for chat in &state.chats {
            let previous = revisions.get(&chat.id).copied();
            if previous == Some(chat.revision()) {
                continue;
            }
            chats.push(ChatUpdate::capture(chat, previous));
            revisions.insert(chat.id, chat.revision());
        }
        Batch {
            settings: state.settings.clone(),
            selected: state.selected,
            sidebar_open: state.sidebar_open,
            ids: state.chats.iter().map(|c| c.id).collect(),
            chats,
            full,
            stamp: self.stamp.clone(),
        }
    }

    pub(crate) fn save(&self, state: &SavedState) -> io::Result<()> {
        // A synchronous flush is used for settings confirmation and shutdown.
        // Waiting here also guarantees an older background write cannot overtake it.
        let _ = self.wait();
        let batch = self.batch(state);
        let result = database::save(&self.path, &batch);
        if result.is_err() {
            self.revisions.borrow_mut().clear();
        }
        result
    }

    pub(crate) fn save_background(&self, state: &SavedState) -> bool {
        if self.pending.borrow().is_some() {
            return false;
        }
        let batch = self.batch(state);
        let path = self.path.clone();
        *self.pending.borrow_mut() =
            Some(std::thread::spawn(move || database::save(&path, &batch)));
        true
    }

    pub(crate) fn is_saving(&self) -> bool {
        self.pending.borrow().is_some()
    }

    /// Whether a save in the background has finished, or why it failed.
    pub(crate) fn poll(&self) -> io::Result<bool> {
        if self
            .pending
            .borrow()
            .as_ref()
            .is_some_and(|job| job.is_finished())
        {
            self.wait()?;
            return Ok(true);
        }
        Ok(false)
    }

    fn wait(&self) -> io::Result<()> {
        if let Some(job) = self.pending.borrow_mut().take() {
            let result = job
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("storage worker stopped")));
            if result.is_err() {
                self.revisions.borrow_mut().clear();
            }
            result?;
        }
        Ok(())
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = self.wait();
    }
}

/// Whether a copy of a database of `size` bytes leaves room to save on a disk with
/// `room` bytes free: as much again as the database, and some. A disk that does not
/// say is copied to.
fn room_for_backup(size: u64, room: Option<u64>) -> bool {
    room.is_none_or(|room| room >= size.saturating_mul(2).saturating_add(ROOM_AFTER_BACKUP))
}

#[cfg(test)]
mod tests;
