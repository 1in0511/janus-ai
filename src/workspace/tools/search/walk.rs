//! Walks the workspace for a search with several threads. Each takes the next entry, a
//! folder to list or a file to look into, from one list in the order results are shown
//! in, so what is not looked at when the time is up is what comes last.
use super::{globs::Globs, shown};
use crate::workspace::{
    paths::here,
    tools::{Stop, ignore::Ignores},
};
use cap_std::fs::{Dir, DirEntry, FileType};
use janus::core::Lock;
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Condvar, Mutex, PoisonError},
    time::{Duration, Instant},
};

/// Folders of dependencies and build output, left out unless asked for.
pub(super) const DEPENDENCIES: [&str; 2] = ["node_modules", "target"];
/// A folder deeper than this is most likely a link loop's copies: the rest goes on.
const MAX_DEPTH: usize = 64;
/// More threads than this wait for the disk rather than for each other's work.
const MAX_THREADS: usize = 8;

/// When a search ends though there is more to look at.
pub(super) struct Until<'a> {
    pub stop: &'a Stop,
    pub time: Instant,
}

impl Until<'_> {
    pub(super) fn passed(&self) -> bool {
        self.stop.is_set() || Instant::now() >= self.time
    }
}

/// What a glob asked for and a search still passed over, by why.
#[derive(Clone, Copy, Default)]
pub(super) struct Skipped {
    pub hidden: usize,
    pub ignored: usize,
    pub dependencies: usize,
    pub links: usize,
    pub unreadable: usize,
    pub binary: usize,
    pub large: usize,
}

impl Skipped {
    fn add(&mut self, other: Self) {
        self.hidden += other.hidden;
        self.ignored += other.ignored;
        self.dependencies += other.dependencies;
        self.links += other.links;
        self.unreadable += other.unreadable;
        self.binary += other.binary;
        self.large += other.large;
    }
}

/// What came of looking into a file.
pub(super) enum Visit<T> {
    Found(T),
    Nothing,
    /// To be looked into once everything else has been.
    Later,
    /// The time was up before its end.
    Unfinished,
}

enum Kind {
    Folder {
        depth: usize,
        ignores: Ignores,
    },
    File,
    /// A file put off until everything else has been looked at.
    Late,
}

struct Entry {
    path: PathBuf,
    kind: Kind,
}

struct Queue {
    /// The next is the last one.
    entries: VecDeque<Entry>,
    /// Threads looking at an entry, which may add more, and threads waiting for more.
    busy: usize,
    idle: usize,
}

/// A walk through `root` and the folders below it.
pub(super) struct Walk<'a> {
    pub dir: &'a Dir,
    /// The file or folder searched, relative to the workspace; empty for all of it.
    pub root: &'a Path,
    pub globs: &'a Globs,
    /// Hidden and ignored files and dependencies too.
    pub everything: bool,
    /// The rules that apply to `root` itself.
    pub ignores: Ignores,
    pub until: &'a Until<'a>,
}

pub(super) struct Walked<T> {
    /// In the order of their paths.
    pub found: Vec<(PathBuf, T)>,
    pub skipped: Skipped,
    /// How many files and folders the time did not suffice for, and the first of them.
    pub left: Option<(usize, String)>,
}

impl Walk<'_> {
    /// Looks into every file asked for, with a `visit` for each thread. It is told
    /// whether the file had been put off.
    pub(super) fn run<T: Send, V>(&self, visitor: impl Fn() -> V + Sync) -> Walked<T>
    where
        V: FnMut(&Path, bool, &mut Skipped) -> Visit<T>,
    {
        let folder = self.dir.is_dir(here(self.root));
        let first = match folder {
            true => Some(Kind::Folder {
                depth: 0,
                ignores: self.ignores.clone(),
            }),
            false if self.globs.ask_for(&shown(self.root)) => Some(Kind::File),
            false => None,
        };
        let first = first.map(|kind| Entry {
            path: self.root.to_path_buf(),
            kind,
        });
        let queue = Mutex::new(Queue {
            entries: first.into_iter().collect(),
            busy: 0,
            idle: 0,
        });
        let more = Condvar::new();
        let work = || {
            let mut visit = visitor();
            let (mut found, mut skipped) = (Vec::new(), Skipped::default());
            while let Some(entry) = self.next(&queue, &more) {
                let (mut then, mut last) = (Vec::new(), None);
                match entry.kind {
                    Kind::Folder { depth, ignores } => {
                        match self.list(&entry.path, depth, &ignores, &mut skipped) {
                            Some(entries) => then = entries,
                            None => then.push(Entry {
                                path: entry.path,
                                kind: Kind::Folder { depth, ignores },
                            }),
                        }
                    }
                    kind => match visit(&entry.path, matches!(kind, Kind::Late), &mut skipped) {
                        Visit::Found(what) => found.push((entry.path, what)),
                        Visit::Nothing => {}
                        Visit::Later => {
                            last = Some(Entry {
                                path: entry.path,
                                kind: Kind::Late,
                            })
                        }
                        Visit::Unfinished => then.push(Entry {
                            path: entry.path,
                            kind,
                        }),
                    },
                }
                let mut queue = queue.locked();
                queue.entries.extend(then.into_iter().rev());
                if let Some(entry) = last {
                    queue.entries.push_front(entry);
                }
                queue.busy -= 1;
                if queue.idle > 0 {
                    more.notify_all();
                }
            }
            (found, skipped)
        };
        let threads = match folder {
            true => std::thread::available_parallelism().map_or(1, |threads| threads.get()),
            false => 1,
        };
        let mut found = Vec::new();
        let mut skipped = Skipped::default();
        std::thread::scope(|scope| {
            // This thread works too, so a search goes on where no other can be started.
            let others: Vec<_> = (1..threads.min(MAX_THREADS))
                .map_while(|_| std::thread::Builder::new().spawn_scoped(scope, work).ok())
                .collect();
            let mut done = vec![work()];
            for other in others {
                match other.join() {
                    Ok(other) => done.push(other),
                    Err(panic) => std::panic::resume_unwind(panic),
                }
            }
            for (more, passed_over) in done {
                found.extend(more);
                skipped.add(passed_over);
            }
        });
        found.sort_by(|(a, _), (b, _)| a.cmp(b));
        let left = queue
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner)
            .entries;
        let first = left.iter().map(|entry| &entry.path).min();
        Walked {
            found,
            skipped,
            left: first.map(|first| (left.len(), shown(first))),
        }
    }

    /// The next entry to look at; `None` once there is no more, or no more time.
    fn next(&self, queue: &Mutex<Queue>, more: &Condvar) -> Option<Entry> {
        let mut queue = queue.locked();
        loop {
            if self.until.passed() {
                return None;
            }
            if let Some(entry) = queue.entries.pop_back() {
                queue.busy += 1;
                return Some(entry);
            }
            if queue.busy == 0 {
                return None;
            }
            queue.idle += 1;
            // Looked at again now and then, as nobody says when the time is up.
            queue = more
                .wait_timeout(queue, Duration::from_millis(50))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
            queue.idle -= 1;
        }
    }

    /// The entries of the folder at `path` to look at, in the order of their names; `None`
    /// when the time was up before its end.
    fn list(
        &self,
        path: &Path,
        depth: usize,
        above: &Ignores,
        skipped: &mut Skipped,
    ) -> Option<Vec<Entry>> {
        // A folder that cannot be read, as another user's database files, is left out.
        let Ok(listing) = self.dir.read_dir(here(path)) else {
            skipped.unreadable += 1;
            return Some(Vec::new());
        };
        let mut names = Vec::new();
        for (index, entry) in listing.enumerate() {
            if index % 1024 == 1023 && self.until.passed() {
                return None;
            }
            match entry.map(|entry| (entry.file_name(), kind(&entry))) {
                Ok((name, Some(kind))) => names.push((name, kind)),
                _ => skipped.unreadable += 1,
            }
        }
        names.sort_by(|(a, _), (b, _)| a.cmp(b));
        let ignores = match names
            .iter()
            .any(|(name, _)| name == ".gitignore" || name == ".git")
        {
            true if !self.everything => above.within(self.dir, path),
            _ => above.clone(),
        };
        let name_hidden = self.everything || self.globs.name_hidden();
        let mut entries = Vec::new();
        for (name, kind) in names {
            // A repository's own store is never what is looked for.
            if name == ".git" {
                continue;
            }
            let path = path.join(&name);
            let shown = shown(&path);
            let name = name.to_string_lossy();
            // Folders no glob can reach into are not walked, so a narrow glob such as
            // 'src/app/**/*.ts' does not take the time to walk the rest of the tree.
            let asked = (kind.is_dir() || kind.is_symlink())
                && self.either(&path, &shown, |path| self.globs.reach_into(path))
                || !kind.is_dir() && self.either(&path, &shown, |path| self.globs.ask_for(path));
            if !asked {
                continue;
            }
            if !self.everything {
                let why = if kind.is_dir() && DEPENDENCIES.contains(&name.as_ref()) {
                    Some(&mut skipped.dependencies)
                } else if !name_hidden && name.starts_with('.') {
                    Some(&mut skipped.hidden)
                } else if ignores.ignores(&shown, kind.is_dir()) {
                    Some(&mut skipped.ignored)
                } else {
                    None
                };
                if let Some(count) = why {
                    *count += 1;
                    continue;
                }
            }
            if kind.is_symlink() {
                skipped.links += 1;
            } else if kind.is_dir() && depth >= MAX_DEPTH {
                skipped.unreadable += 1;
            } else if kind.is_dir() {
                entries.push(Entry {
                    path,
                    kind: Kind::Folder {
                        depth: depth + 1,
                        ignores: ignores.clone(),
                    },
                });
            } else if kind.is_file() {
                entries.push(Entry {
                    path,
                    kind: Kind::File,
                });
            }
        }
        Some(entries)
    }

    /// Whether `asked` holds for an entry as its path is from the workspace root, or from
    /// the folder searched: a glob may spell either, as 'src/**/*.ts' with path 'src' does.
    fn either(&self, path: &Path, shown: &str, asked: impl Fn(&str) -> bool) -> bool {
        let below = || path.strip_prefix(self.root).ok().map(super::shown);
        asked(shown)
            || !self.root.as_os_str().is_empty() && below().is_some_and(|path| asked(&path))
    }
}

/// What an entry is, itself and not what a link leads to. Some file systems leave that
/// out of a folder's listing.
fn kind(entry: &DirEntry) -> Option<FileType> {
    let told = |kind: &FileType| kind.is_dir() || kind.is_file() || kind.is_symlink();
    entry
        .file_type()
        .ok()
        .filter(told)
        .or_else(|| Some(entry.metadata().ok()?.file_type()))
}
