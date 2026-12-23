mod authoring;
mod directories;
mod edit;
mod files;
mod ignore;
pub(crate) mod image;
mod journal;
pub(crate) mod kept;
mod page;
pub(crate) mod patch;
pub(super) mod search;
pub(super) mod seen;
mod transfer;
mod undo;
mod web;
pub(crate) use web::{
    Page, html_text, leads_inside, public, read_page, read_picture,
    search::{Found, find},
};

/// Where `web_search` and web search in chats go, for tests to point elsewhere.
#[cfg(test)]
pub(crate) fn web_search_endpoint() -> &'static std::sync::Mutex<Option<String>> {
    &web::search::TEST_ENDPOINT
}

/// Names and the address each leads to, for tests to look up without the network.
#[cfg(test)]
pub(crate) fn test_hosts() -> &'static std::sync::Mutex<Vec<(String, std::net::IpAddr)>> {
    &web::TEST_HOSTS
}

use super::Workspace;
use crate::domain::changes::FileChange;
use serde_json::{Value, json};
use std::path::Path;

pub(super) const MAX_FILE_BYTES: usize = 1_048_576;
pub(super) const MAX_OUTPUT_BYTES: usize = 65_536;

/// Set when nobody waits for a tool any more, as its request was stopped. A tool that
/// looks at much asks now and then, and ends early; a change that has begun is finished.
#[derive(Clone, Debug, Default)]
pub(crate) struct Stop(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Stop {
    pub(crate) fn set(&self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    pub(crate) fn is_set(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Ends a tool here once it is set.
    fn check(&self) -> Result<(), String> {
        match self.is_set() {
            true => Err(t!("已停止，没有做完", "Stopped before it was done").into()),
            false => Ok(()),
        }
    }
}

/// Sets its flag when it is dropped, with the future that waits for the tool.
struct Waiting(Stop);

impl Drop for Waiting {
    fn drop(&mut self) {
        self.0.set();
    }
}

pub(crate) struct ToolResult {
    pub output: String,
    pub change: Option<FileChange>,
    pub additional_changes: Vec<FileChange>,
    /// A picture for the model to look at, sent after the round.
    pub image: Option<crate::domain::attachment::Attachment>,
}

impl ToolResult {
    pub(crate) fn new(result: Result<Value, String>, mut changes: Vec<FileChange>) -> Self {
        let output = result
            .unwrap_or_else(|error| json!({"error":error}))
            .to_string();
        let change = (!changes.is_empty()).then(|| changes.remove(0));
        Self {
            output,
            change,
            additional_changes: changes,
            image: None,
        }
    }

    /// Adds a field to the result, which every tool gives as a JSON object.
    pub(crate) fn add(&mut self, field: &str, value: Value) {
        if let Ok(Value::Object(mut fields)) = serde_json::from_str(&self.output) {
            fields.insert(field.into(), value);
            self.output = Value::Object(fields).to_string();
        }
    }

    /// Adds what the model is to know of the call to the result, after any note there.
    pub(crate) fn add_note(&mut self, note: &str) {
        if let Ok(mut output @ Value::Object(_)) = serde_json::from_str(&self.output) {
            add_note(&mut output, note);
            self.output = output.to_string();
        }
    }
}

/// Adds `note` to a result, a JSON object, after any note there.
fn add_note(output: &mut Value, note: &str) {
    let note = match output["note"].as_str() {
        Some(there) => format!("{there} {note}"),
        None => note.to_owned(),
    };
    output["note"] = note.into();
}

pub(crate) fn arguments(source: &str) -> Result<Value, String> {
    if source.len() > MAX_FILE_BYTES + 65_536 {
        return Err(t!("工具参数过大", "The tool arguments are too large").into());
    }
    // No arguments at all, as some models send for a tool that needs none.
    if source.trim().is_empty() {
        return Ok(Value::Object(Default::default()));
    }
    let mut value: Value = match serde_json::from_str(source) {
        Ok(value) => value,
        Err(error) => mended(source).map_err(|why| match why {
            Some(why) => why,
            None => tf!(
                "工具参数不是有效 JSON：{error}",
                "The tool arguments are not valid JSON: {error}"
            ),
        })?,
    };
    // The object encoded once more, as a string, as some servers pass it on.
    if let Value::String(inner) = &value
        && let Ok(object @ Value::Object(_)) = serde_json::from_str::<Value>(inner)
    {
        value = object;
    }
    if !value.is_object() {
        return Err(t!(
            "工具参数必须是 JSON 对象",
            "The tool arguments must be a JSON object"
        )
        .into());
    }
    Ok(value)
}

/// Tool arguments as smaller models get JSON wrong, mended where what they meant is
/// plain: the object fenced as a Markdown code block, a line break or tab typed as is in
/// a string, a backslash that escapes nothing (`"\.rs$"`, and `\b` and `\f`, which
/// such text means as written), a comma before a closing
/// bracket, and text after the object. Two objects, as the arguments of two calls run
/// together, are turned away with a reason rather than one of them run.
fn mended(source: &str) -> Result<Value, Option<String>> {
    let mut text = source.trim();
    if let Some(fenced) = text.strip_prefix("```") {
        let fenced = fenced.trim_start_matches(|c: char| c.is_ascii_alphanumeric());
        text = fenced.trim().strip_suffix("```").unwrap_or(fenced).trim();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut mended = String::with_capacity(text.len() + 16);
    let (mut quoted, mut escaped) = (false, false);
    for (at, &c) in chars.iter().enumerate() {
        if escaped {
            escaped = false;
            // `\b` and `\f` are kept as written: in text a model forgot to escape they
            // are a regular expression's word boundary or a Windows path, never a
            // backspace or a form feed.
            let unicode = || {
                chars.len() > at + 4 && chars[at + 1..=at + 4].iter().all(char::is_ascii_hexdigit)
            };
            if matches!(c, '"' | '\\' | '/' | 'n' | 'r' | 't') || c == 'u' && unicode() {
                mended.push(c);
                continue;
            }
            // The backslash itself, and then the character as in any string.
            mended.push('\\');
        } else if !quoted {
            let closes = || {
                chars[at + 1..]
                    .iter()
                    .find(|c| !c.is_whitespace())
                    .is_some_and(|c| matches!(c, '}' | ']'))
            };
            match c {
                '"' => quoted = true,
                ',' if closes() => continue,
                _ => {}
            }
            mended.push(c);
            continue;
        } else if c == '\\' {
            escaped = true;
        } else if c == '"' {
            quoted = false;
        }
        match c {
            '\n' => mended.push_str("\\n"),
            '\r' => mended.push_str("\\r"),
            '\t' => mended.push_str("\\t"),
            c if (c as u32) < 0x20 => mended.push_str(&format!("\\u{:04x}", c as u32)),
            c => mended.push(c),
        }
    }
    let mut values = serde_json::Deserializer::from_str(&mended).into_iter::<Value>();
    let value @ Value::Object(_) = values.next().and_then(Result::ok).ok_or(None)? else {
        return Err(None);
    };
    if mended[values.byte_offset()..]
        .trim_start()
        .starts_with(['{', '['])
    {
        return Err(Some(t!(
            "工具参数里有不止一个 JSON 对象，像是把几次调用的参数写在了一起；请每次调用只传一个对象",
            "The tool arguments hold more than one JSON object, as if several calls' arguments ran together; pass one object per call"
        ).into()));
    }
    Ok(value)
}

pub(super) fn string<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| tf!("缺少字符串参数 {key}", "Missing string argument {key}"))
}

/// Marks a page to fetch, after its call was allowed, with whether its name led to this
/// computer or the local network when it was looked up for that.
pub(crate) const INSIDE: &str = "janus_inside";

pub(super) fn flag(value: &Value, key: &str) -> bool {
    value.get(key).and_then(boolean).unwrap_or(false)
}

/// A whole-number argument named `key`; see [`whole_number`].
pub(crate) fn number(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(whole_number)
}

/// A whole number, also as smaller models write one: in a string, as `"50"`, or with a
/// zero fraction, as `50.0`. Ignoring it instead would read from the wrong line.
pub(crate) fn whole_number(value: &Value) -> Option<u64> {
    match value {
        Value::Number(number) => number.as_u64().or_else(|| {
            number
                .as_f64()
                .filter(|n| n.fract() == 0.0 && (0.0..9.0e15).contains(n))
                .map(|n| n as u64)
        }),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

/// A yes or no, also as smaller models write one: `"true"` or `"false"` in a string.
/// Ignoring `"append": "true"` would overwrite a file meant to be added to.
pub(crate) fn boolean(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(yes) => Some(*yes),
        Value::String(text) => match text.trim().to_ascii_lowercase().as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// How many of the files a command changed its result names, beside how many there were.
const PATHS_TOLD: usize = 20;

impl Workspace {
    /// A path as a model wrote it, made relative where it is one in full inside the
    /// workspace, so changes are recorded as the path within it, and, outside Windows,
    /// with `\\` separators as `/`.
    fn local(&self, path: &str) -> String {
        let path = self.inside(path).unwrap_or_else(|| path.to_owned());
        match cfg!(windows) {
            true => path,
            false => path.replace('\\', "/"),
        }
    }

    /// Tool arguments with their paths made local. Those in a patch given as text are when
    /// it is read.
    fn local_paths(&self, mut args: Value) -> Value {
        let local = |value: Option<&mut Value>| {
            if let Some(Value::String(path)) = value {
                *path = self.local(path);
            }
        };
        for key in ["path", "source", "destination"] {
            local(args.get_mut(key));
        }
        // apply_patch names its files in its edits.
        if let Some(Value::Array(edits)) = args.get_mut("edits") {
            for edit in edits {
                local(edit.get_mut("path"));
            }
        }
        args
    }

    #[cfg(test)]
    pub(crate) fn execute(&self, name: &str, source: &str) -> ToolResult {
        self.run(name, source, &Stop::default())
    }

    /// Runs a tool that works on files, on this thread. One told to stop before it starts
    /// does nothing.
    fn run(&self, name: &str, source: &str, stop: &Stop) -> ToolResult {
        if let Err(stopped) = stop.check() {
            return ToolResult::new(Err(stopped), Vec::new());
        }
        let arguments = |source: &str| arguments(source).map(|args| self.local_paths(args));
        if name == "view_image" {
            return match arguments(source).and_then(|args| image::view(self, &args)) {
                Ok((output, picture)) => ToolResult {
                    image: Some(picture),
                    ..ToolResult::new(Ok(output), Vec::new())
                },
                Err(error) => ToolResult::new(Err(error), Vec::new()),
            };
        }
        let mut changes = Vec::new();
        let result = arguments(source).and_then(|args| match name {
            "list_directory" | "create_directory" | "delete_directory" => {
                directories::execute(self, name, &args, &mut changes, stop)
            }
            "read_file" | "write_file" | "edit_file" | "delete_file" => {
                files::execute(self, name, &args, &mut changes, stop)
            }
            "create_skill" => authoring::skill(self, &args, &mut changes),
            "apply_patch" => patch::execute(self, &args, &mut changes),
            "move_path" | "copy_file" => transfer::execute(self, name, &args, &mut changes),
            "glob_files" | "search_files" => search::execute(self, name, &args, stop),
            "run_command" => Err(t!(
                "命令工具必须通过异步执行入口调用",
                "The command tool must be called through the asynchronous entry point"
            )
            .into()),
            _ => Err(tf!(
                "未知的工作区工具：{name}",
                "Unknown workspace tool: {name}"
            )),
        });
        ToolResult::new(result, changes)
    }

    pub(crate) async fn execute_async(
        &self,
        name: &str,
        source: &str,
        progress: impl FnMut(&str),
    ) -> ToolResult {
        self.execute_until(name, source, Stop::default(), progress)
            .await
    }

    /// Runs a tool until it is done, or `stop` is set and it can end early. Dropping the
    /// future sets it.
    pub(crate) async fn execute_until(
        &self,
        name: &str,
        source: &str,
        stop: Stop,
        progress: impl FnMut(&str),
    ) -> ToolResult {
        if name == "run_command" {
            let args = match arguments(source) {
                Ok(args) => args,
                Err(error) => return ToolResult::new(Err(error), Vec::new()),
            };
            // Snapshots around the command find the text files it changed, so they can
            // be shown and undone like the file tools' changes.
            let watch = journal::watch(&self.root);
            let workspace = self.clone();
            let before = tokio::task::spawn_blocking(move || {
                let snapshots = super::snapshots::Snapshots::open(&workspace)?;
                let tree = snapshots.take()?;
                let outside = snapshots.outside();
                Some((snapshots, tree, outside))
            })
            .await
            .ok()
            .flatten();
            // What it changes is read only once it ends: a reply stopped before then
            // keeps this as the step's output, so undo says what it cannot put back.
            let mut progress = progress;
            progress(
                &json!({"stdout":"","stderr":"","running":true,"changes_unrecorded":true})
                    .to_string(),
            );
            let unrecorded = move |line: &str| match serde_json::from_str::<Value>(line) {
                Ok(Value::Object(mut fields)) => {
                    fields.insert("changes_unrecorded".into(), json!(true));
                    progress(&Value::Object(fields).to_string());
                }
                _ => progress(line),
            };
            let mut result = super::command::run(self, &args, unrecorded).await;
            let mut changes = Vec::new();
            let root = self.root.clone();
            let changed = match before {
                Some((snapshots, before, outside)) => tokio::task::spawn_blocking(move || {
                    let after = snapshots.take()?;
                    let mut changed = snapshots.changes(&before, &after);
                    if changed.unknown {
                        return None;
                    }
                    // Large and ignored files it changed or removed are not in the
                    // snapshots, and undo cannot put them back either.
                    let mut outside = outside.changed(&root);
                    outside.retain(|path| !changed.created.contains(path));
                    changed.untracked.extend(outside);
                    // What undo cannot put back is copied from the snapshot before it.
                    let mut keeper = kept::Keeper::new(&root);
                    for (path, bytes) in std::mem::take(&mut changed.lost) {
                        keeper.keep_bytes(Path::new(&path), &bytes);
                    }
                    let mut kept = json!({});
                    files::kept_note(&mut kept, &keeper);
                    Some((changed, kept))
                })
                .await
                .ok()
                .flatten(),
                None => None,
            };
            // Files another request in this workspace wrote meanwhile are its changes,
            // not this command's, and a command that ran beside another found each
            // other's: undoing them would revert that work.
            let seen = watch.seen();
            drop(watch);
            let changed = changed.and_then(|(mut changed, kept)| {
                if seen.shared {
                    return None;
                }
                changed
                    .changes
                    .retain(|change| !seen.written.contains(&change.path));
                changed.created.retain(|path| !seen.written.contains(path));
                changed
                    .untracked
                    .retain(|path| !seen.written.contains(path));
                Some((changed, kept))
            });
            match (changed, &mut result) {
                (Some((changed, kept)), Ok(output)) => {
                    for (name, value) in kept.as_object().into_iter().flatten() {
                        match value.as_str().filter(|_| name == "note") {
                            // The command's result may have a note of its own.
                            Some(note) => add_note(output, note),
                            None => output[name] = value.clone(),
                        }
                    }
                    let known = changed.changes.iter().map(|change| &change.path);
                    let paths: Vec<&String> = known.chain(&changed.untracked).collect();
                    let count = paths.len() + changed.created.len();
                    if count > 0 {
                        output["files_changed"] = json!(count);
                    }
                    if !paths.is_empty() {
                        output["changed_paths"] = json!(paths[..paths.len().min(PATHS_TOLD)]);
                    }
                    if !changed.created.is_empty() {
                        output["files_created"] = json!(changed.created);
                    }
                    // Undo leaves new files, and those it could not keep, as they are.
                    let left = changed.created.len() + changed.untracked.len();
                    if left > 0 {
                        output["not_undoable"] = json!(left);
                    }
                    changes = changed.changes;
                }
                (Some((changed, _)), Err(_)) => changes = changed.changes,
                // Too many files, too slow to read or no Git: what the command changed is
                // not known, so undo cannot put it back.
                (None, Ok(output)) => output["changes_unrecorded"] = json!(true),
                (None, Err(_)) => {}
            }
            ToolResult::new(result, changes)
        } else if name == "web_search" {
            let result = match arguments(source) {
                Ok(args) => web::search::search(&self.network, &args).await,
                Err(error) => Err(error),
            };
            ToolResult::new(result, Vec::new())
        } else if name == "fetch_url" {
            let result = match arguments(source) {
                Ok(args) => web::fetch(&self.network, &args).await,
                Err(error) => Err(error),
            };
            ToolResult::new(result, Vec::new())
        } else {
            // On a thread of its own: on this one, nothing would hear of a stop meanwhile.
            let waiting = Waiting(stop.clone());
            let (workspace, name, source) = (self.clone(), name.to_owned(), source.to_owned());
            let run = move || {
                let result = workspace.run(&name, &source, &stop);
                let paths = result.change.iter().chain(&result.additional_changes);
                journal::wrote(&workspace.root, paths.map(|change| change.path.as_str()));
                result
            };
            let result = tokio::task::spawn_blocking(run).await;
            drop(waiting);
            // A tool that panicked has left a crash report; the request goes on.
            result.unwrap_or_else(|_| {
                ToolResult::new(Err(crate::crash::internal_error()), Vec::new())
            })
        }
    }
}
