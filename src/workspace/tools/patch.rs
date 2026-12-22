//! `apply_patch`: many changes to files at once, given as a patch or as a list of edits.
//! What it leaves of each file is worked out first, without writing; then all of it is
//! written, or none.

pub(crate) mod commit;
mod place;
mod text;
pub(crate) use text::{in_command, looks_like};

use super::{
    edit::{Places, edited_by, with_mark},
    files,
    kept::Keeper,
    seen::Held,
    string,
};
use crate::{
    domain::changes::{FileChange, line_counts},
    workspace::{
        Workspace,
        paths::{denied, is_entry_link, writable},
    },
};
use cap_std::fs::Dir;
use serde_json::{Value, json};
use std::{
    io,
    path::{Path, PathBuf},
};
use text::Section;

pub(super) fn execute(
    workspace: &Workspace,
    args: &Value,
    changes: &mut Vec<FileChange>,
) -> Result<Value, String> {
    let dir = workspace.dir()?;
    let plan = Plan::of(workspace, &dir, args)?;
    let mut keeper = Keeper::new(&workspace.root);
    if let Err(error) = commit::write(&dir, &plan.files, &mut keeper) {
        // Everything is as it was, so no copy is needed.
        keeper.discard();
        return Err(error);
    }
    let mut output = plan.output();
    files::kept_note(&mut output, &keeper);
    plan.saw();
    changes.extend(plan.changes());
    Ok(output)
}

impl Workspace {
    /// What an `apply_patch` call would change, for it to be shown or turned away before it
    /// is made.
    pub(crate) fn patched(&self, args: &Value) -> Result<Vec<FileChange>, String> {
        let dir = self.dir()?;
        let args = self.local_paths(args.clone());
        Ok(Plan::of(self, &dir, &args)?.changes())
    }
}

/// The files a patch names, and those it deletes and moves: what tells which tools it
/// stands in for.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Outline {
    pub paths: Vec<String>,
    pub deleted: Vec<String>,
    pub moved: Vec<String>,
}

/// The changes of a patch given as text; none where a list of edits is.
fn given(args: &Value) -> Result<Vec<Section<'_>>, String> {
    match args.get("patch") {
        None => Ok(Vec::new()),
        Some(_) if args.get("edits").is_some() => Err(t!(
            "patch 和 edits 只能给一个",
            "give either patch or edits, not both"
        )
        .into()),
        Some(_) => text::parse(string(args, "patch")?),
    }
}

/// What an `apply_patch` call is about, by its arguments alone.
pub(crate) fn outline(args: &Value) -> Result<Outline, String> {
    let mut outline = Outline::default();
    let edits = args["edits"].as_array();
    for edit in edits.into_iter().flatten() {
        outline
            .paths
            .extend(edit["path"].as_str().map(str::to_owned));
    }
    for section in given(args)? {
        let (path, to) = match section {
            Section::Add { path, .. } => (path, None),
            Section::Delete { path } => {
                outline.deleted.push(path.to_owned());
                (path, None)
            }
            Section::Update { path, to, .. } => {
                outline.moved.extend(to.map(|_| path.to_owned()));
                (path, to)
            }
        };
        let paths = [Some(path), to].into_iter().flatten();
        outline.paths.extend(paths.map(str::to_owned));
    }
    Ok(outline)
}

/// A file a patch touches: what is there, and what the patch leaves.
struct File {
    /// As the patch names it.
    name: String,
    path: PathBuf,
    now: Now,
    left: Left,
    /// Which of the files it was before it was moved here.
    from: Option<usize>,
    /// Whether what was here is written over, with no word of what it was.
    over: bool,
    /// Where the text that edits wrote stands.
    places: Places,
}

enum Now {
    Nothing,
    Text(String),
    /// A link, or a file that is not text or too large to be edited, and why it is not.
    Other {
        link: bool,
        why: String,
    },
}

#[derive(Clone)]
enum Left {
    Nothing,
    Text(String),
    /// What this one of the files holds now, as it is.
    Whole(usize),
}

/// What a patch leaves of the files it touches, worked out one change after another, each
/// on what those before it left.
struct Plan<'a> {
    workspace: &'a Workspace,
    dir: &'a Dir,
    files: Vec<File>,
    /// How many edits were given, where it is a list of them.
    edits: Option<usize>,
}

impl<'a> Plan<'a> {
    fn of(workspace: &'a Workspace, dir: &'a Dir, args: &Value) -> Result<Self, String> {
        let mut plan = Self {
            workspace,
            dir,
            files: Vec::new(),
            edits: None,
        };
        let sections = given(args)?;
        if sections.is_empty() {
            plan.edits(args)?;
        }
        for section in sections {
            plan.section(section)?;
        }
        Ok(plan)
    }

    fn edits(&mut self, args: &Value) -> Result<(), String> {
        let edits = args
            .get("edits")
            .and_then(Value::as_array)
            .filter(|e| !e.is_empty() && e.len() <= 64)
            .ok_or(t!(
                "请给出 patch，或 1 到 64 项 edits",
                "Give a patch, or edits with 1 to 64 text edits"
            ))?;
        self.edits = Some(edits.len());
        for (index, edit) in edits.iter().enumerate() {
            // Which edit failed, among many in several files, is said with why.
            self.edit(edit).map_err(|error| {
                let path = edit["path"].as_str().unwrap_or_default();
                tf!(
                    "edits[{index}]（{path}）：{error}",
                    "edits[{index}] ({path}): {error}"
                )
            })?;
        }
        Ok(())
    }

    fn edit(&mut self, edit: &Value) -> Result<(), String> {
        let at = self.known(string(edit, "path")?, false)?;
        // Lines are where they were read only until an edit moves them.
        let read = self.files[at].places.replacements == 0;
        let edited = with_mark(self.text(at)?, |body| edited_by(body, edit, read))?;
        let file = &mut self.files[at];
        file.places.add(&edited);
        file.left = Left::Text(edited.text);
        Ok(())
    }

    fn section(&mut self, section: Section) -> Result<(), String> {
        let named = |name: &str, error: String| match error.contains(name) {
            true => error,
            false => tf!("{name}：{error}", "{name}: {error}"),
        };
        match section {
            Section::Add { path, text } => {
                let path = self.workspace.local(path);
                self.add(&path, text).map_err(|error| named(&path, error))
            }
            Section::Delete { path } => {
                let path = self.workspace.local(path);
                self.known(&path, true)
                    .map(|at| self.files[at].left = Left::Nothing)
                    .map_err(|error| named(&path, error))
            }
            Section::Update { path, to, hunks } => {
                let path = self.workspace.local(path);
                let to = to.map(|to| self.workspace.local(to));
                self.update(&path, to.as_deref(), &hunks)
                    .map_err(|error| named(&path, error))
            }
        }
    }

    fn add(&mut self, name: &str, mut text: String) -> Result<(), String> {
        let at = self.at(name, false)?;
        match &self.files[at].left {
            Left::Nothing => {}
            // Over a file that is there, as write_file writes it.
            Left::Text(there) => {
                if let Some(kind) = files::shown_as_text(&self.files[at].path, there) {
                    return Err(files::keeps(name, kind));
                }
                if files::uses_crlf(there) {
                    text = files::to_crlf(&text);
                }
                if there.starts_with('\u{feff}') && !text.starts_with('\u{feff}') {
                    text.insert(0, '\u{feff}');
                }
                self.files[at].over = true;
            }
            Left::Whole(_) => {
                return Err(tf!(
                    "{name} 已存在，而且不是可以改写的文本；请写到新文件，确实要替换时先删除它",
                    "{name} already exists and is no text that can be written over; write a new file instead, or delete it first if replacing it is really meant"
                ));
            }
        }
        self.files[at].left = Left::Text(text);
        self.files[at].places = Places::default();
        Ok(())
    }

    fn update(&mut self, name: &str, to: Option<&str>, hunks: &[text::Hunk]) -> Result<(), String> {
        let at = self.known(name, to.is_some())?;
        if !hunks.is_empty() {
            let mut places = std::mem::take(&mut self.files[at].places);
            let text = place::applied(self.text(at)?, hunks, &mut places)?;
            self.files[at].places = places;
            self.files[at].left = Left::Text(text);
        }
        let Some(to) = to else {
            return Ok(());
        };
        let path = self.place(to, true)?;
        let there = match self.find(&path) {
            Some(there) if there == at && self.files[at].path == path => return Ok(()),
            // Its own name in another spelling, as where only the case changes on a file
            // system that ignores it: free once the file has left it.
            Some(there) if there == at => self.put(to, path, Now::Nothing),
            Some(there) => there,
            None => {
                let now = now(self.dir, &path)?;
                self.put(to, path, now)
            }
        };
        if !matches!(self.files[there].left, Left::Nothing) {
            return Err(tf!(
                "要移到的 {to} 已存在，不会覆盖；确实要替换时先在补丁里删除它",
                "{to}, where it is to be moved, already exists and will not be overwritten; delete it first in the patch if replacing it is really meant"
            ));
        }
        let file = &mut self.files[at];
        let left = std::mem::replace(&mut file.left, Left::Nothing);
        let places = std::mem::take(&mut file.places);
        let from = file.from.take().unwrap_or(at);
        let moved = &mut self.files[there];
        moved.left = left;
        moved.places = places;
        moved.from = (from != there).then_some(from);
        Ok(())
    }

    /// The file `name` leads to, which must be there by now; with `entry` a link itself
    /// rather than what it leads to.
    fn known(&mut self, name: &str, entry: bool) -> Result<usize, String> {
        let at = self.at(name, entry)?;
        match self.files[at].left {
            Left::Nothing => Err(self.workspace.missing(name)),
            _ => Ok(at),
        }
    }

    /// The file `name` leads to, whether or not there is one.
    fn at(&mut self, name: &str, entry: bool) -> Result<usize, String> {
        let path = self.place(name, entry)?;
        match self.find(&path) {
            Some(at) => Ok(at),
            None => {
                let now = now(self.dir, &path)?;
                Ok(self.put(name, path, now))
            }
        }
    }

    fn find(&self, path: &Path) -> Option<usize> {
        let mut files = self.files.iter();
        files.position(|file| file.path == path || same_file(self.dir, &file.path, path))
    }

    fn put(&mut self, name: &str, path: PathBuf, now: Now) -> usize {
        let at = self.files.len();
        let left = match &now {
            Now::Nothing => Left::Nothing,
            Now::Text(text) => Left::Text(text.clone()),
            Now::Other { .. } => Left::Whole(at),
        };
        self.files.push(File {
            name: name.into(),
            path,
            now,
            left,
            from: None,
            over: false,
            places: Places::default(),
        });
        at
    }

    /// The text one of the files has by now, to be changed in part.
    fn text(&self, at: usize) -> Result<&str, String> {
        let file = &self.files[at];
        match (&file.left, &file.now) {
            (Left::Text(text), _) => Ok(text),
            (_, Now::Other { link: true, .. }) => Err(t!(
                "这是链接，不能同时移动和修改；请改它指向的文件，或只移动链接",
                "that is a link, which cannot be moved and changed at once; change the file it leads to, or only move the link"
            )
            .into()),
            (_, Now::Other { why, .. }) => Err(files::not_text(&file.path, why)),
            _ => Err(self.workspace.missing(&file.name)),
        }
    }

    /// Where `name` is or will be, also in folders that are not there yet.
    fn place(&self, name: &str, entry: bool) -> Result<PathBuf, String> {
        if name.ends_with(['/', '\\']) {
            return Err(tf!(
                "{name} 是文件夹；补丁里要写文件路径，不能以 / 结尾",
                "{name} names a folder; a patch takes the path of a file, not one ending in /"
            ));
        }
        let located = match entry {
            true => self.workspace.locate_entry(self.dir, name, true),
            false => self.workspace.locate(self.dir, name, true),
        };
        let path = located.or_else(|error| {
            let (Some(parent), Some(file)) =
                (Path::new(name).parent(), Path::new(name).file_name())
            else {
                return Err(error);
            };
            let tree = self
                .workspace
                .locate_tree(self.dir, &parent.to_string_lossy());
            match tree {
                Ok(tree) if self.dir.symlink_metadata(&tree).is_err() => Ok(tree.join(file)),
                _ => Err(error),
            }
        })?;
        writable(&path)?;
        Ok(path)
    }

    /// What the patch does, as undo takes it back: newest first, and what was moved from a
    /// file only after that one is back.
    fn changes(&self) -> Vec<FileChange> {
        let change = |file: &File, before: Option<&str>, after: &str| FileChange {
            path: file.name.clone(),
            before: before.map(str::to_owned),
            after: after.to_owned(),
        };
        let mut changes = Vec::new();
        for file in &self.files {
            if let (Now::Text(now), Left::Nothing | Left::Whole(_)) = (&file.now, &file.left) {
                changes.push(change(file, Some(now), ""));
            }
        }
        for file in &self.files {
            let Left::Text(left) = &file.left else {
                continue;
            };
            let moved = file.from.and_then(|from| match &self.files[from].now {
                Now::Text(text) => Some(text.as_str()),
                _ => None,
            });
            match (&file.now, moved) {
                (Now::Text(now), _) if now == left => {}
                (Now::Text(now), _) => changes.push(change(file, Some(now), left)),
                (_, Some(moved)) => {
                    changes.push(change(file, None, moved));
                    if moved != left {
                        changes.push(change(file, Some(moved), left));
                    }
                }
                (_, None) => changes.push(change(file, None, left)),
            }
        }
        changes
    }

    /// Remembers what the model has seen of the files.
    fn saw(&self) {
        let seen = &self.workspace.seen;
        for file in &self.files {
            let Left::Text(left) = &file.left else {
                continue;
            };
            let origin = file.from.map_or(file, |from| &self.files[from]);
            // Hunks and edits say nothing of what else the file holds.
            let whole = match &origin.now {
                _ if file.over => true,
                Now::Text(now) => seen.held(&origin.path, now.as_bytes()) == Held::AsSeen,
                _ => true,
            };
            if whole {
                seen.saw(&file.path, left.as_bytes());
            }
        }
    }

    /// The result: each file with what was done to it, and how many lines that was.
    fn output(&self) -> Value {
        let mut listed = Vec::new();
        let mut notes = Vec::new();
        let (mut added, mut removed, mut not_undoable) = (0, 0, 0);
        for (at, file) in self.files.iter().enumerate() {
            let moved = file.from.map(|from| &self.files[from]);
            let origin = moved.unwrap_or(file);
            let before = match &origin.now {
                Now::Text(text) => Some(text.as_str()),
                _ => None,
            };
            let after = match &file.left {
                Left::Text(text) => Some(text.as_str()),
                _ => None,
            };
            // What only passed through a name, or left it for another, is told there.
            let left_for = self.files.iter().any(|file| file.from == Some(at));
            let done = match (&file.now, &file.left) {
                (_, Left::Nothing) if left_for => continue,
                (Now::Nothing, Left::Nothing) => continue,
                (_, Left::Nothing) => "deleted",
                _ if moved.is_some() => "moved",
                (Now::Nothing, _) => "created",
                _ if before == after => "unchanged",
                (Now::Text(_), _) if !file.over => "updated",
                _ => "replaced",
            };
            let mut told = json!({"path":file.name,"done":done});
            if let Some(moved) = moved {
                told["moved_from"] = json!(moved.name);
            }
            if file.places.replacements > 0
                && let Some(after) = after
            {
                if self.edits.is_some() {
                    told["replacements"] = json!(file.places.replacements);
                }
                told["at_lines"] = json!(file.places.lines(after));
            }
            if before.is_some() || after.is_some() {
                let lines = line_counts(before.unwrap_or(""), after.unwrap_or(""));
                told["lines_added"] = json!(lines.0);
                told["lines_removed"] = json!(lines.1);
                added += lines.0;
                removed += lines.1;
            }
            // What was no text is not put back by undo, nor moved back.
            let lost = |file: &File| matches!(file.now, Now::Other { link: false, .. });
            if done != "unchanged" && (lost(file) || lost(origin)) {
                not_undoable += 1;
            }
            if let (true, Now::Text(now)) = (file.over && done == "replaced", &file.now) {
                let held = self.workspace.seen.held(&file.path, now.as_bytes());
                let note = files::replaced_unseen(held, now.lines().count(), now.len(), true);
                notes.extend(note.map(|note| format!("{}: {note}", file.name)));
            }
            listed.push(told);
        }
        let mut output = json!({
            "patched_files": listed.len(),
            "files": listed,
            "lines_added": added,
            "lines_removed": removed,
        });
        if let Some(edits) = self.edits {
            output["edits"] = json!(edits);
        }
        if not_undoable > 0 {
            output["not_undoable"] = json!(not_undoable);
        }
        if !notes.is_empty() {
            output["note"] = json!(notes.join(" "));
        }
        output
    }
}

/// What is at `path`, which must not be a folder.
fn now(dir: &Dir, path: &Path) -> Result<Now, String> {
    let metadata = match dir.symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Now::Nothing),
        Err(error) => {
            return Err(denied(
                &error,
                t!("无法读取文件信息", "Cannot read the file information"),
            ));
        }
    };
    if is_entry_link(&metadata) {
        let why = String::new();
        return Ok(Now::Other { link: true, why });
    }
    if metadata.is_dir() {
        return Err(tf!(
            "{} 是文件夹，补丁只改文件；移动用 move_path，删除用 delete_directory",
            "{} is a folder, and a patch changes files; move it with move_path or delete it with delete_directory",
            path.display()
        ));
    }
    Ok(match files::read_text(dir, path) {
        Ok(text) => Now::Text(text),
        Err(why) => Now::Other { link: false, why },
    })
}

/// Whether `a` and `b` are one file: the same path, or paths that lead to one file, as
/// two that differ only in case do on a file system that ignores it, and the two
/// Unicode spellings of a name such as `café` do on macOS.
fn same_file(dir: &Dir, a: &Path, b: &Path) -> bool {
    let alike = a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase();
    match (dir.symlink_metadata(a), dir.symlink_metadata(b)) {
        // A file with more than one name of its own, a hard link, is written apart under
        // each, as before.
        (Ok(a), Ok(b)) => super::transfer::same_entry(&a, &b) && (alike || one_name(&a)),
        _ => false,
    }
}

/// Whether a file has only one name: then another path that leads to it is another
/// spelling of that name.
#[cfg(unix)]
fn one_name(metadata: &cap_std::fs::Metadata) -> bool {
    use cap_std::fs::MetadataExt;
    metadata.nlink() == 1
}

/// Windows names apart only by case here, which `same_entry` takes on trust.
#[cfg(not(unix))]
fn one_name(_: &cap_std::fs::Metadata) -> bool {
    false
}
