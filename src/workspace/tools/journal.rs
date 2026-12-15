//! What else wrote in a workspace while a command ran there. A command's changes are
//! found by comparing snapshots taken before and after it, which finds every file that
//! changed meanwhile, by anyone: another chat's request in the same workspace may write
//! files then, or run a command of its own. Undoing the command must not revert those.
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, MutexGuard},
};

#[derive(Default)]
struct Open {
    next: u64,
    commands: HashMap<u64, Seen>,
}

/// What a command running in a workspace has seen others do there so far.
#[derive(Clone, Default)]
pub(super) struct Seen {
    /// Files the file tools wrote.
    pub written: HashSet<String>,
    /// Whether another command ran at the same time.
    pub shared: bool,
}

static OPEN: LazyLock<Mutex<HashMap<PathBuf, Open>>> = LazyLock::new(Default::default);

fn open() -> MutexGuard<'static, HashMap<PathBuf, Open>> {
    OPEN.lock().unwrap_or_else(|error| error.into_inner())
}

/// Kept while a command runs in the workspace at `root`, until dropped.
pub(super) struct Watch {
    root: PathBuf,
    id: u64,
}

pub(super) fn watch(root: &Path) -> Watch {
    let mut open = open();
    let workspace = open.entry(root.to_owned()).or_default();
    let id = workspace.next;
    workspace.next += 1;
    let shared = !workspace.commands.is_empty();
    for seen in workspace.commands.values_mut() {
        seen.shared |= shared;
    }
    workspace.commands.insert(
        id,
        Seen {
            shared,
            ..Default::default()
        },
    );
    Watch {
        root: root.to_owned(),
        id,
    }
}

/// Notes the files a file tool wrote in the workspace at `root`.
pub(super) fn wrote<'a>(root: &Path, paths: impl IntoIterator<Item = &'a str> + Clone) {
    let mut open = open();
    if let Some(workspace) = open.get_mut(root) {
        for seen in workspace.commands.values_mut() {
            seen.written
                .extend(paths.clone().into_iter().map(str::to_owned));
        }
    }
}

impl Watch {
    pub(super) fn seen(&self) -> Seen {
        open()
            .get(&self.root)
            .and_then(|workspace| workspace.commands.get(&self.id))
            .cloned()
            .unwrap_or_default()
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let mut open = open();
        if let Some(workspace) = open.get_mut(&self.root) {
            workspace.commands.remove(&self.id);
            if workspace.commands.is_empty() {
                open.remove(&self.root);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_sees_what_else_wrote_in_its_workspace_while_it_ran() {
        let root = Path::new("/journal-test/project");
        wrote(root, ["before.txt"]);
        let first = watch(root);
        wrote(root, ["a.txt", "b.txt"]);
        wrote(Path::new("/journal-test/other"), ["c.txt"]);
        let seen = first.seen();
        assert_eq!(seen.written.len(), 2);
        assert!(seen.written.contains("a.txt") && !seen.shared);
        // Two at once each see the other.
        let second = watch(root);
        assert!(first.seen().shared && second.seen().shared);
        assert!(second.seen().written.is_empty());
        drop(first);
        drop(second);
        assert!(open().get(root).is_none(), "nothing is kept once none runs");
    }
}
