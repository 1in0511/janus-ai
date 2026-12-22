//! What the model last saw of each file, so that it can be told when it writes over
//! something else.

use janus::core::Lock;
use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
};

/// The content of the files read and written in a session, as a hash of each. The copies
/// of a workspace share it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Seen(Arc<Mutex<HashMap<PathBuf, u64>>>);

/// What a file holds against what the model last saw of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Held {
    AsSeen,
    Changed,
    NeverSeen,
}

impl Seen {
    pub(super) fn saw(&self, path: &Path, content: &[u8]) {
        self.0.locked().insert(name(path), hash(content));
    }

    pub(super) fn held(&self, path: &Path, content: &[u8]) -> Held {
        match self.0.locked().get(&name(path)) {
            Some(seen) if *seen == hash(content) => Held::AsSeen,
            Some(_) => Held::Changed,
            None => Held::NeverSeen,
        }
    }
}

/// The path without a leading `./`, which a file that is not there yet is found under, and
/// as the file systems of the system usually tell names apart.
fn name(path: &Path) -> PathBuf {
    let path: PathBuf = path
        .components()
        .filter(|part| *part != Component::CurDir)
        .collect();
    match path.to_str() {
        Some(path) if cfg!(any(windows, target_os = "macos")) => path.to_lowercase().into(),
        _ => path,
    }
}

fn hash(content: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    content.hash(&mut hasher);
    hasher.finish()
}
