//! A call as the model wrote it, made into one a built-in tool takes: tools of other
//! agents by their names and arguments, numbers out of range, arguments there is no use
//! for. What was changed is told with the result. What cannot be taken as meant is
//! refused before anybody is asked to allow it, with all that is wrong with it at once.

use super::catalog::{self, Tool};
use crate::workspace::tools::{boolean, patch, whole_number};
use serde_json::{Map, Value, json};

type Fields = Map<String, Value>;

/// The call a model meant, where it wrote another.
pub(super) struct Meant {
    pub tool: &'static str,
    pub args: Value,
    /// What was read differently, for the model.
    pub notes: Vec<String>,
}

/// The call of a built-in tool that `name` and `args` ask for, where that is not the call
/// as written: the tool of another agent, arguments under other names or as text, a
/// command to go on in the background. None where the call stands as it is. `posix`:
/// whether commands run in a POSIX shell.
pub(super) fn meant(name: &str, args: &Value, posix: bool) -> Option<Meant> {
    let mut fields = args.as_object()?.clone();
    let mut notes = Vec::new();
    let mut tool = match catalog::get(name) {
        Some(tool) => tool,
        None => {
            let tool = catalog::get(translated(name, &mut fields, posix)?)?;
            let written = shortened(catalog::bare(name));
            notes.push(format!("{written} is {} here.", tool.name));
            tool
        }
    };
    let mut fitted = Value::Object(fields);
    fit(&tool.parameters, &mut fitted);
    if let Some(fields) = fitted.as_object_mut() {
        if tool.name == "run_command"
            && let Some(patch) = patch_in(fields)
        {
            *fields = Fields::from_iter([("patch".to_owned(), patch.into())]);
            notes.push("apply_patch is a tool of its own here, not a command.".into());
            tool = catalog::get("apply_patch")?;
        }
        // PowerShell quotes otherwise.
        if let (true, Some(Value::Array(parts))) = (posix, fields.get("command"))
            && let Some(line) = catalog::command_line(parts)
        {
            fields.insert("command".into(), line.into());
        }
        tool = redirected(tool, fields, &mut notes);
    }
    fit(&tool.parameters, &mut fitted);
    (tool.name != name || fitted != *args).then_some(Meant {
        tool: &tool.name,
        args: fitted,
        notes,
    })
}

/// The built-in tool a name of another agent's tool plainly stands for: models trained
/// on those agents call them here too. A shell's name says nothing of commands that run
/// in another one.
fn plainly(name: &str, posix: bool) -> Option<&'static str> {
    Some(match catalog::key(catalog::bare(name)).as_str() {
        "read" | "view" | "cat" | "openfile" | "viewfile" | "readtextfile" => "read_file",
        "bash" | "sh" | "zsh" | "runbash" if posix => "run_command",
        "shell" | "localshell" | "shellcommand" | "runshellcommand" | "execcommand"
        | "container.exec" | "executecommand" | "runterminalcmd" | "runterminalcommand"
        | "runinterminal" => "run_command",
        "edit" | "strreplace" | "searchreplace" | "replace" => "edit_file",
        "multiedit" => "apply_patch",
        "write" | "writetofile" | "createfile" | "newfile" => "write_file",
        "glob" | "findfiles" => "glob_files",
        "grep" | "rg" | "ripgrep" | "grepsearch" | "searchfilecontent" => "search_files",
        "ls" | "listdir" | "listfiles" | "listfolder" => "list_directory",
        "webfetch" | "fetchwebpage" | "readurl" => "fetch_url",
        "searchweb" | "googlewebsearch" | "googlesearch" => "web_search",
        "askuserquestion" => "ask_user",
        "bashoutput" => "read_process_output",
        "writestdin" => "send_process_input",
        "killbash" | "killshell" => "stop_process",
        _ => return None,
    })
}

/// The built-in tool to point at for a name that is not one of this chat's tools, also
/// where the name could mean more than it.
pub(super) fn counterpart(name: &str) -> Option<&'static str> {
    plainly(name, true).or_else(|| {
        Some(match catalog::key(catalog::bare(name)).as_str() {
            "open" | "readfiles" => "read_file",
            "powershell" | "terminal" | "exec" | "execute" | "runcmd" | "cmd" | "command" => {
                "run_command"
            }
            "strreplaceeditor" | "strreplacebasededittool" | "replaceinfile" | "editfiles" => {
                "edit_file"
            }
            "create" => "write_file",
            "find" | "filesearch" | "findbyname" => "glob_files",
            "search" | "codebasesearch" | "searchcode" | "searchfile" => "search_files",
            "dir" => "list_directory",
            "fetch" | "browse" | "openurl" | "curl" => "fetch_url",
            "bingsearch" | "internetsearch" => "web_search",
            "applydiff" | "patch" | "diff" => "apply_patch",
            "mkdir" | "createfolder" => "create_directory",
            "rm" | "delete" | "remove" | "deletepath" => "delete_file",
            "mv" | "move" | "rename" | "renamefile" | "movefile" => "move_path",
            "cp" | "copy" => "copy_file",
            "askfollowupquestion" | "askquestion" | "question" | "ask" => "ask_user",
            _ => return None,
        })
    })
}

/// The built-in tool for a call of another agent's tool, with the arguments only that
/// tool has brought over.
fn translated(name: &str, fields: &mut Fields, posix: bool) -> Option<&'static str> {
    // One tool that reads, creates and edits, by its `command`.
    if matches!(
        catalog::key(catalog::bare(name)).as_str(),
        "strreplaceeditor" | "strreplacebasededittool"
    ) {
        let tool = match fields.get("command").and_then(Value::as_str)? {
            "view" => "read_file",
            "create" => "write_file",
            "str_replace" => "edit_file",
            _ => return None,
        };
        fields.remove("command");
        // It leaves the new text out where the old one is to go.
        if tool == "edit_file" && named(fields, "new_text").is_none() {
            fields.insert("new_text".into(), "".into());
        }
        return Some(tool);
    }
    let tool = plainly(name, posix)?;
    if tool == "search_files" {
        let schema = &catalog::get(tool)?.parameters;
        ripgrep(fields, schema["properties"].get("output").is_some());
    }
    Some(tool)
}

/// Grep's arguments, some named like ripgrep's options, as `search_files` takes them. Its
/// pattern is a regular expression. `outputs`: whether the tool can return the files, or
/// counts, alone.
fn ripgrep(fields: &mut Fields, outputs: bool) {
    if named(fields, "regex").is_none() {
        fields.insert("regex".into(), true.into());
    }
    let around = ["-A", "-B", "-C"]
        .iter()
        .filter_map(|name| fields.remove(*name))
        .filter_map(|lines| whole_number(&lines))
        .max();
    if let Some(lines) = around {
        fields.insert("context_lines".into(), lines.into());
    }
    if let Some(ignore) = fields.remove("-i") {
        fields.insert("case_insensitive".into(), ignore);
    }
    // Lines always come with their numbers.
    fields.remove("-n");
    let output = match fields.get("output_mode").and_then(Value::as_str) {
        Some("content") => "lines",
        Some("files_with_matches") => "files",
        Some("count") => "count",
        _ => return,
    };
    if outputs {
        fields.insert("output".into(), output.into());
    }
    if outputs || output == "lines" {
        fields.remove("output_mode");
    }
}

/// The tool that does what the arguments of a call to `tool` ask for, which are changed
/// to suit it.
fn redirected(tool: &'static Tool, fields: &mut Fields, notes: &mut Vec<String>) -> &'static Tool {
    let mut other = None;
    match tool.name.as_str() {
        "run_command" => {
            time_limit(fields, notes);
            if background(fields) {
                fields.remove("timeout_ms");
                notes.push(
                    "A command in the background is start_process here; read_process_output reads what it prints."
                        .into(),
                );
                other = Some("start_process");
            }
        }
        "start_process" => {
            background(fields);
        }
        // An empty write waits for output where other agents' tools take it.
        "send_process_input"
            if fields.contains_key("session_id")
                && fields.get("input").is_none_or(|input| input == "")
                && fields.get("close_stdin").and_then(boolean) != Some(true) =>
        {
            fields.remove("input");
            fields.remove("close_stdin");
            other = Some("read_process_output");
        }
        "edit_file" if fields.contains_key("edits") => {
            gather(fields);
            other = Some("apply_patch");
        }
        "apply_patch" => {
            patch_text(fields);
            gather(fields);
        }
        "read_file" => range(fields),
        "write_file" => contents(fields, notes),
        "ask_user" => questions(fields),
        _ => {}
    }
    other.and_then(catalog::get).unwrap_or(tool)
}

/// Whether a command is to go on in the background, which other agents' command tools
/// are told by an argument, taken out here.
fn background(fields: &mut Fields) -> bool {
    let mut later = false;
    fields.retain(|name, value| {
        let asks = matches!(
            catalog::key(name).as_str(),
            "runinbackground" | "background" | "isbackground"
        );
        match boolean(value).filter(|_| asks) {
            Some(yes) => later |= yes,
            None => return true,
        }
        false
    });
    later
}

/// A command's time limit as `timeout_ms`, also where it is named `timeout`, which some
/// agents count in seconds and others in milliseconds, or is far too short: no command
/// gets less than a tenth of a second on purpose, so such a number means seconds.
fn time_limit(fields: &mut Fields, notes: &mut Vec<String>) {
    let name = match fields.contains_key("timeout_ms") {
        true => Some("timeout_ms".to_owned()),
        false => fields
            .keys()
            .find(|name| catalog::key(name).starts_with("timeout"))
            .cloned(),
    };
    let Some((name, limit)) = name.and_then(|name| {
        let limit = whole_number(&fields[&name])?;
        Some((name, limit))
    }) else {
        return;
    };
    let seconds = match catalog::key(&name).as_str() {
        "timeoutms" | "timeoutmilliseconds" => (1..100).contains(&limit),
        "timeout" => (1..=3600).contains(&limit),
        "timeoutsec" | "timeoutsecs" | "timeoutseconds" => true,
        _ => return,
    };
    fields.remove(&name);
    let limit = match seconds {
        true => limit.saturating_mul(1000),
        false => limit,
    };
    if seconds && limit > 0 {
        notes.push(format!("{name} was taken as seconds: timeout_ms {limit}."));
    }
    fields.insert("timeout_ms".into(), limit.into());
}

/// The patch in a command that does nothing but hand one to another agent's
/// `apply_patch` program: `["apply_patch", patch]`, or in a here-document of a shell.
fn patch_in(fields: &Fields) -> Option<String> {
    // Its paths would be those of another folder.
    let elsewhere = fields.get("working_directory");
    if elsewhere.is_some_and(|folder| folder != "." && folder != "") {
        return None;
    }
    let script = match fields.get("command")? {
        Value::String(script) => script,
        Value::Array(parts) => match parts.as_slice() {
            [Value::String(program), Value::String(text)] if program == "apply_patch" => {
                return patch::looks_like(text).then(|| text.clone());
            }
            [_, Value::String(flag), Value::String(script)]
                if flag.starts_with('-') && flag.ends_with('c') =>
            {
                script
            }
            _ => return None,
        },
        _ => return None,
    };
    patch::in_command(script).map(str::to_owned)
}

/// A patch given as text, under whatever name or in place of the edits, as `patch`; its
/// line breaks may have been escaped twice, which leaves it one line.
fn patch_text(fields: &mut Fields) {
    let read = |text: &str| match text.contains('\n') {
        true => Some(text.to_owned()),
        false => serde_json::from_str(&format!("\"{text}\"")).ok(),
    };
    let mut given = fields.iter().filter_map(|(name, value)| {
        let text = value.as_str().and_then(read)?;
        patch::looks_like(&text).then(|| (name.clone(), text))
    });
    if let (Some((name, text)), None) = (given.next(), given.next()) {
        fields.remove(&name);
        fields.insert("patch".into(), text.into());
    }
}

/// Edits of one file, named beside them as MultiEdit names it, or one edit given to the
/// tool for many, as a list of edits that each name their file.
fn gather(fields: &mut Fields) {
    if let Some(Value::String(text)) = fields.get("edits")
        && let Ok(list @ Value::Array(_)) = serde_json::from_str(text)
    {
        fields.insert("edits".into(), list);
    }
    if !fields.contains_key("edits") && named(fields, "old_text").is_some() {
        let edit = std::mem::take(fields);
        fields.insert("edits".into(), json!([edit]));
        return;
    }
    let Some(name) = named(fields, "path").map(str::to_owned) else {
        return;
    };
    let path = fields[&name].clone();
    let mut filled = false;
    if let Some(Value::Array(edits)) = fields.get_mut("edits") {
        for edit in edits.iter_mut().filter_map(Value::as_object_mut) {
            if named(edit, "path").is_none() {
                edit.insert("path".into(), path.clone());
                filled = true;
            }
        }
    }
    // Where every edit names its own file, what this one was for is not known.
    if filled {
        fields.remove(&name);
    }
}

/// The lines to read, given as the first and the last, as a start and a count.
fn range(fields: &mut Fields) {
    let ends = |value: &Value| match value {
        Value::Array(ends) => match ends.as_slice() {
            [first, last] => Some((first.as_i64()?, last.as_i64()?)),
            _ => None,
        },
        Value::String(text) => {
            let (first, last) = text.split_once('-')?;
            Some((first.trim().parse().ok()?, last.trim().parse().ok()?))
        }
        _ => None,
    };
    let given = ["view_range", "line_range", "range", "line_count"]
        .into_iter()
        .find_map(|name| Some((name, ends(fields.get(name)?)?)));
    if let Some((name, (first, last))) = given {
        fields.remove(name);
        fields.insert("start_line".into(), first.into());
        fields.insert("end_line".into(), last.into());
    }
    let name = fields
        .keys()
        .find(|name| {
            matches!(
                catalog::key(name).as_str(),
                "endline" | "lineend" | "toline"
            )
        })
        .cloned();
    let Some((name, last)) = name.and_then(|name| {
        let last = match &fields[&name] {
            Value::String(text) => text.trim().parse().ok()?,
            number => number.as_i64()?,
        };
        Some((name, last))
    }) else {
        return;
    };
    let first = fields
        .get("start_line")
        .and_then(Value::as_i64)
        .map_or(1, |first| first.max(1));
    if fields.contains_key("line_count") || last != -1 && last < first {
        return;
    }
    fields.remove(&name);
    // -1 is the end of the file.
    if last != -1 {
        fields.insert("line_count".into(), (last - first + 1).into());
    }
}

/// What to write where it was given as JSON rather than text, and a mode that adds to the
/// file.
fn contents(fields: &mut Fields, notes: &mut Vec<String>) {
    let json_file = fields
        .get("path")
        .and_then(Value::as_str)
        .is_some_and(|path| path.to_ascii_lowercase().contains(".json"));
    if let Some(content) = fields.get("content")
        && (content.is_object() || json_file && content.is_array())
        && let Ok(text) = serde_json::to_string_pretty(content)
    {
        fields.insert("content".into(), format!("{text}\n").into());
        notes.push(
            "content was JSON, not text: it was written indented, with its keys sorted.".into(),
        );
    }
    if let Some("a" | "append") = fields.get("mode").and_then(Value::as_str) {
        fields.remove("mode");
        fields.insert("append".into(), true.into());
    }
}

/// Questions as AskUserQuestion takes them: those without an id are numbered, and an
/// option with a description of its own becomes one text. One question may come without
/// the list around it.
fn questions(fields: &mut Fields) {
    if !fields.contains_key("questions") && fields.contains_key("question") {
        let question = std::mem::take(fields);
        fields.insert("questions".into(), json!([question]));
    }
    let Some(Value::Array(questions)) = fields.get_mut("questions") else {
        return;
    };
    for (at, question) in questions.iter_mut().enumerate() {
        if question.is_string() {
            *question = json!({ "question": question });
        }
        let Some(question) = question.as_object_mut() else {
            continue;
        };
        question
            .entry("id")
            .or_insert_with(|| format!("q{}", at + 1).into());
        let Some(Value::Array(options)) = question.get_mut("options") else {
            continue;
        };
        for option in options {
            let text = |name: &str| option[name].as_str().filter(|text| !text.trim().is_empty());
            let joined = match (text("label"), text("description")) {
                (Some(label), Some(description)) => format!("{label}: {description}"),
                (Some(label), None) => label.to_owned(),
                _ => continue,
            };
            *option = joined.into();
        }
    }
}

/// Names of arguments taken for the built-in tools alone, beside those of
/// [`catalog::SYNONYMS`].
const NAMES: &[(&str, &[&str])] = &[
    ("path", &["relative_workspace_path", "search_directory"]),
    ("old_text", &["target_content", "original_text"]),
    ("new_text", &["replacement_content", "updated_text"]),
    ("replace_all", &["allow_multiple", "all_occurrences"]),
    (
        "glob",
        &["include", "include_pattern", "file_pattern", "glob_pattern"],
    ),
    ("regex", &["is_regex", "is_regexp", "regexp"]),
    ("limit", &["head_limit", "max_results", "num_results"]),
    ("session_id", &["bash_id", "shell_id", "task_id"]),
    ("input", &["chars"]),
    ("wait_ms", &["yield_time_ms"]),
    ("start", &["offset", "start_index", "next_start"]),
    ("options", &["choices"]),
    ("multiple", &["multi_select"]),
];

/// Whether `name` is what another agent's tool, or a model with a way of its own
/// (`filePath`), calls the argument `wanted`.
fn names(wanted: &str, name: &str) -> bool {
    let key = catalog::key(name);
    key == catalog::key(wanted)
        || [catalog::SYNONYMS, NAMES]
            .into_iter()
            .flatten()
            .filter(|(argument, _)| *argument == wanted)
            .flat_map(|(_, others)| others.iter())
            .any(|other| catalog::key(other) == key)
}

/// The name the argument `wanted` was given under; none where it was not given, or where
/// two names could be it.
fn named<'a>(fields: &'a Fields, wanted: &str) -> Option<&'a str> {
    if let Some((name, _)) = fields.get_key_value(wanted) {
        return Some(name);
    }
    let mut given = fields.keys().filter(|name| names(wanted, name));
    match (given.next(), given.next()) {
        (Some(name), None) => Some(name),
        _ => None,
    }
}

/// Arguments under the names, and in the types, `schema` gives them, those of objects in
/// lists included. What cannot be read as meant stays as it is.
fn fit(schema: &Value, value: &mut Value) {
    match value {
        Value::Object(fields) => {
            let Some(properties) = schema["properties"].as_object() else {
                return;
            };
            // Services that want every argument named send null for one not given.
            fields.retain(|_, value| !value.is_null());
            for wanted in properties.keys() {
                if fields.contains_key(wanted) {
                    continue;
                }
                let mut given = fields
                    .keys()
                    .filter(|name| !properties.contains_key(*name) && names(wanted, name));
                if let (Some(name), None) = (given.next().cloned(), given.next())
                    && let Some(value) = fields.remove(&name)
                {
                    fields.insert(wanted.clone(), value);
                }
            }
            for (name, value) in fields.iter_mut() {
                if let Some(schema) = properties.get(name) {
                    typed(schema, value);
                    fit(schema, value);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                typed(&schema["items"], item);
                fit(&schema["items"], item);
            }
        }
        _ => {}
    }
}

/// One argument in the type its schema names, where what was written reads as one:
/// `"50"`, `"true"`, a list written as text, one object where a list of them belongs.
fn typed(schema: &Value, value: &mut Value) {
    let read = |text: &str| serde_json::from_str::<Value>(text).ok();
    let fitted = match (schema["type"].as_str(), &*value) {
        (Some("string"), Value::Number(_) | Value::Bool(_)) => Some(value.to_string().into()),
        (Some("array"), Value::Object(_)) if schema["items"]["type"] == "object" => {
            Some(json!([value]))
        }
        (Some("array"), Value::String(text)) => read(text).filter(Value::is_array),
        (Some("object"), Value::String(text)) => read(text).filter(Value::is_object),
        _ => catalog::typed(schema, value),
    };
    if let Some(fitted) = fitted {
        *value = fitted;
    }
}

/// Makes the arguments of a call to `tool` ones it takes: those it has no use for are
/// left out and numbers are brought into range, both told in `notes`. Where some still do
/// not fit, or one cannot be left out, the error names each with what was expected.
pub(super) fn check(tool: &Tool, args: &mut Value, notes: &mut Vec<String>) -> Result<(), String> {
    let mut look = Look {
        tool,
        ignored: Vec::new(),
        notes: Vec::new(),
        problems: Vec::new(),
    };
    look.over("", &tool.parameters, args);
    let validator = jsonschema::validator_for(&tool.parameters).map_err(|e| e.to_string())?;
    look.problems
        .extend(validator.iter_errors(args).map(|error| problem(&error)));
    // One of two arguments, which not every service takes a schema for.
    if tool.name == "apply_patch" {
        let told = match (args.get("patch"), args.get("edits")) {
            (None, None) => Some(t!("缺少 patch 或 edits", "patch or edits is missing")),
            (Some(_), Some(_)) => Some(t!(
                "patch 和 edits 只能给一个",
                "give either patch or edits, not both"
            )),
            _ => None,
        };
        let problem = told.map(|told| ("patch".to_owned(), told.to_owned()));
        look.problems.extend(problem);
    }
    let ignored = look.ignored.join(", ");
    if look.problems.is_empty() {
        notes.append(&mut look.notes);
        if !ignored.is_empty() {
            let takes = match arguments(&tool.parameters) {
                takes if takes.is_empty() => "no arguments".to_owned(),
                takes => takes,
            };
            notes.push(format!("Ignored: {ignored}. {} takes {takes}.", tool.name));
        }
        return Ok(());
    }
    // What the tool takes where one of its own arguments is wrong, and what each item of
    // a list takes where one of those is.
    let mut takes: Vec<String> = Vec::new();
    for (at, _) in look.problems.iter().take(PROBLEMS) {
        let (of, schema) = match at.split_once('[') {
            Some((list, _)) => (
                tf!("{list} 的每一项", "each of {list}"),
                &tool.parameters["properties"][list]["items"],
            ),
            None => (tool.name.clone(), &tool.parameters),
        };
        let line = tf!("{of} 接受 {}", "{of} takes {}", arguments(schema));
        if !takes.contains(&line) {
            takes.push(line);
        }
    }
    let mut problems: Vec<String> = look.problems.iter().map(|(_, told)| told.clone()).collect();
    if problems.len() > PROBLEMS {
        let more = problems.len() - PROBLEMS;
        problems.truncate(PROBLEMS);
        problems.push(tf!("另有 {more} 处", "{more} more"));
    }
    if !ignored.is_empty() {
        problems.push(tf!("不认识 {ignored}", "{ignored} not known"));
    }
    let and = t!("；", "; ");
    Err(tf!(
        "参数有误，这次调用没有执行：{}。{}",
        "The call did not run because of its arguments: {}. {}",
        problems.join(and),
        takes.join(and)
    ))
}

/// How many problems, and arguments not known, one answer names.
const PROBLEMS: usize = 3;

struct Look<'a> {
    tool: &'a Tool,
    ignored: Vec<String>,
    notes: Vec<String>,
    /// Where each problem is, and what is told of it.
    problems: Vec<(String, String)>,
}

impl Look<'_> {
    fn over(&mut self, at: &str, schema: &Value, value: &mut Value) {
        match value {
            Value::Object(fields) => self.fields(at, schema, fields),
            Value::Array(items) => {
                for (index, item) in items.iter_mut().enumerate() {
                    self.over(&format!("{at}[{index}]"), &schema["items"], item);
                }
            }
            Value::Number(number) => {
                let Some(given) = number.as_f64() else {
                    return;
                };
                let (least, most) = (schema["minimum"].as_i64(), schema["maximum"].as_i64());
                let (word, limit) = match (least, most) {
                    (_, Some(most)) if given > most as f64 => ("most", most),
                    (Some(least), _) if given < least as f64 => ("least", least),
                    _ => return,
                };
                self.notes.push(format!(
                    "{at} is {limit}, the {word} it can be, not {number}."
                ));
                *value = limit.into();
            }
            _ => {}
        }
    }

    fn fields(&mut self, at: &str, schema: &Value, fields: &mut Fields) {
        let Some(properties) = schema["properties"].as_object() else {
            return;
        };
        for name in fields.keys().cloned().collect::<Vec<_>>() {
            let place = match at {
                "" => shortened(&name),
                at => format!("{at}.{}", shortened(&name)),
            };
            let Some(schema) = properties.get(&name) else {
                let value = fields.remove(&name).unwrap_or_default();
                if let Some(why) = needed(self.tool, &name, &value) {
                    let told = tf!("{place}：{why}", "{place}: {why}");
                    self.problems.push((place, told));
                } else if self.ignored.len() < PROBLEMS {
                    self.ignored.push(place);
                } else if self.ignored.len() == PROBLEMS {
                    self.ignored.push("…".into());
                }
                continue;
            };
            // Zero, for a number that starts higher, asks for no limit or none in
            // particular.
            if fields[&name] == 0 && schema["minimum"].as_i64().is_some_and(|least| least > 0) {
                fields.remove(&name);
                self.notes
                    .push(format!("{place} 0 was left out; the default applies."));
                continue;
            }
            self.over(&place, schema, &mut fields[&name]);
        }
    }
}

/// Arguments that only describe a call, or ask for what is done anyway.
const DESCRIBING: [&str; 20] = [
    "createdirectories",
    "createdirs",
    "description",
    "explanation",
    "force",
    "instruction",
    "instructions",
    "isnewfile",
    "justification",
    "linecount",
    "makedirs",
    "parents",
    "purpose",
    "reason",
    "recursive",
    "requiresapproval",
    "securityrisk",
    "summary",
    "thought",
    "title",
];

/// Why a call cannot run without an argument the tool does not take: it would do
/// something else than was meant. None where the argument can be left out.
fn needed(tool: &Tool, name: &str, value: &Value) -> Option<String> {
    let key = catalog::key(name);
    let given = *value != false && *value != "" && *value != json!({});
    let changes = !matches!(
        tool.group.as_str(),
        "workspace-browser" | "web" | "ask-user"
    );
    let why = match (tool.name.as_str(), key.as_str()) {
        (_, "dryrun" | "preview" | "simulate") if changes && given => t!(
            "这个工具不能试运行，会真的执行",
            "there is no trial run, the call would be carried out"
        ),
        ("run_command" | "start_process", "env" | "environment" | "envvars") if given => t!(
            "请把环境变量写在命令前面，如 NAME=value command",
            "set variables in the command itself, as in NAME=value command"
        ),
        ("run_command", "stdin" | "input") if given => t!(
            "请把输入写进命令，如 command <<'EOF'，或改用 start_process 和 send_process_input",
            "give the input in the command, as in command <<'EOF', or use start_process and send_process_input"
        ),
        ("fetch_url", "method" | "body" | "data" | "json" | "headers")
            if given
                && !value
                    .as_str()
                    .is_some_and(|get| get.eq_ignore_ascii_case("get")) =>
        {
            t!(
                "只能用 GET 读取；其他请求请在 run_command 里用 curl",
                "pages are only read with GET; for other requests use curl in run_command"
            )
        }
        // These replace or remove whole files: what narrowed that must not be lost.
        ("write_file" | "delete_file" | "delete_directory", key) => {
            let harmless = match key {
                "overwrite" => *value == true,
                "mode" => matches!(value.as_str(), Some("w" | "write" | "overwrite" | "create")),
                "encoding" => {
                    let encoding = value.as_str().map(catalog::key);
                    encoding.is_some_and(|name| name.starts_with("utf8"))
                }
                key => DESCRIBING.contains(&key),
            };
            if harmless {
                return None;
            }
            t!(
                "没有这个参数，去掉它可能会多改或多删",
                "not an argument here, and without it more might be changed than was meant"
            )
        }
        _ => return None,
    };
    Some(why.to_owned())
}

/// The arguments a schema describes: those that must be given, then the others, marked
/// with a question mark.
fn arguments(schema: &Value) -> String {
    let required: Vec<&str> = schema["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let optional = schema["properties"]
        .as_object()
        .into_iter()
        .flat_map(Map::keys)
        .filter(|name| !required.contains(&name.as_str()))
        .map(|name| format!("{name}?"));
    let names: Vec<String> = required
        .iter()
        .map(|name| (*name).to_owned())
        .chain(optional)
        .collect();
    names.join(", ")
}

/// Where an argument does not fit the schema, and what is told of it: what was expected
/// and what was given.
fn problem(error: &jsonschema::ValidationError) -> (String, String) {
    use jsonschema::error::{TypeKind, ValidationErrorKind as Kind};
    let mut at = String::new();
    for part in error.instance_path.as_str().split('/').skip(1) {
        match part.parse::<usize>() {
            Ok(index) => at += &format!("[{index}]"),
            Err(_) if at.is_empty() => at += part,
            Err(_) => at += &format!(".{part}"),
        }
    }
    let got = shown(&error.instance);
    let told = match &error.kind {
        Kind::Required { property } => {
            let name = property.as_str().unwrap_or_default();
            at = match at.is_empty() {
                true => name.to_owned(),
                false => format!("{at}.{name}"),
            };
            tf!("缺少 {at}", "{at} is missing")
        }
        Kind::Type {
            kind: TypeKind::Single(kind),
        } => tf!(
            "{at} 应为“{}”，实际是“{got}”",
            "{at}: expected {}, got {got}",
            kind_name(&kind.to_string())
        ),
        Kind::Enum { options } => {
            let options: Vec<&str> = options
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            tf!(
                "{at} 应为 {} 之一，实际是“{got}”",
                "{at}: expected one of {}, got {got}",
                options.join(", ")
            )
        }
        Kind::MinItems { limit } => tf!(
            "{at} 至少要有 {limit} 项",
            "{at}: expected at least {limit}, got fewer"
        ),
        Kind::MaxItems { limit } => tf!(
            "{at} 最多 {limit} 项，实际有 {} 项",
            "{at}: expected at most {limit}, got {}",
            error.instance.as_array().map_or(0, Vec::len)
        ),
        _ => {
            let said = error.masked_with(got.as_str());
            tf!("{at}：{said}", "{at}: {said}")
        }
    };
    (at, told)
}

fn kind_name(kind: &str) -> &'static str {
    match kind {
        "string" => t!("文本", "text"),
        "integer" => t!("整数", "a whole number"),
        "number" => t!("数字", "a number"),
        "boolean" => t!("true 或 false", "true or false"),
        "array" => t!("列表", "a list"),
        "object" => t!("对象", "an object"),
        _ => t!("空值", "nothing"),
    }
}

/// How much of a value or a name is told: a file's whole content never comes back in an
/// error.
const SHOWN: usize = 40;

/// A value as an error names it: itself where it is short, else what it is.
fn shown(value: &Value) -> String {
    match value {
        Value::String(text) if text.chars().count() <= SHOWN && !text.contains('\n') => {
            tf!("{text}", "\"{text}\"")
        }
        Value::String(text) => {
            let length = text.chars().count();
            tf!("{length} 个字符的文本", "{length} characters of text")
        }
        Value::Number(_) | Value::Bool(_) => value.to_string(),
        Value::Array(_) => kind_name("array").into(),
        Value::Object(_) => kind_name("object").into(),
        Value::Null => kind_name("null").into(),
    }
}

fn shortened(name: &str) -> String {
    match name.char_indices().nth(SHOWN) {
        Some((at, _)) => format!("{}…", &name[..at]),
        None => name.to_owned(),
    }
}

#[cfg(test)]
mod tests;
