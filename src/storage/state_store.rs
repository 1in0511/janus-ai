mod database;
mod snapshot;
use snapshot::ChatUpdate;

use crate::domain::{SavedState, Settings};
use std::{cell::RefCell, collections::HashMap, io, path::PathBuf, thread::JoinHandle};

pub(crate) struct Store {
    pub path: PathBuf,
    revisions: RefCell<HashMap<u64, u64>>,
    pending: RefCell<Option<JoinHandle<io::Result<()>>>>,
}

pub(super) struct Batch {
    settings: Settings,
    selected: Option<u64>,
    sidebar_open: bool,
    ids: Vec<u64>,
    chats: Vec<ChatUpdate>,
}

impl Store {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self {
            path,
            revisions: RefCell::default(),
            pending: RefCell::default(),
        }
    }

    pub(crate) fn default_path() -> PathBuf {
        janus::paths::data_directory().join("state.sqlite3")
    }

    pub(crate) fn load(&self) -> io::Result<SavedState> {
        self.wait()?;
        if !self.path.try_exists()? {
            return Ok(SavedState::default());
        }
        let state = database::load(&self.path)?;
        // Deleting a chat or a draft attachment only drops its rows; the files go here,
        // once the saved state is known. A failure leaves files behind, never data lost.
        if let Err(error) = database::sweep_attachments(&self.path) {
            eprintln!("Janus attachments: {error}");
        }
        *self.revisions.borrow_mut() = state
            .chats
            .iter()
            .map(|chat| (chat.id, chat.revision()))
            .collect();
        Ok(state)
    }

    fn batch(&self, state: &SavedState) -> Batch {
        let mut revisions = self.revisions.borrow_mut();
        let ids: std::collections::HashSet<_> = state.chats.iter().map(|chat| chat.id).collect();
        revisions.retain(|id, _| ids.contains(id));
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

    pub(crate) fn poll(&self) -> io::Result<()> {
        if self
            .pending
            .borrow()
            .as_ref()
            .is_some_and(|job| job.is_finished())
        {
            self.wait()?;
        }
        Ok(())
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

#[cfg(test)]
mod tests;
