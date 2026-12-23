//! What a round leaves behind once it is folded: a line for each call that says what it
//! did, to what, and what came of it. For most rounds of today's models, which seldom
//! write anything beside their calls, these lines are all the model still sees of them.
use crate::inference::ToolCall;
use janus_context::head;
use serde_json::Value;

/// The longest path, command, pattern or address in a line, in characters.
const SUBJECT_CHARS: usize = 120;
/// The longest account of what came of a call.
const OUTCOME_CHARS: usize = 160;
/// The files that a command's output or a listing names, in characters: where to look
/// again is what the lines of folded calls are read for most.
const FILES_CHARS: usize = 240;
/// What a call brought that keeps applying (the user's answers, a skill, a folder's
/// rules) stays in the line in full, up to this weight.
const LASTING_BYTES: usize = 8 * 1024;
/// Weight of what the model wrote beside its calls that stays with their lines.
const NOTE_BYTES: usize = 2048;

/// The first `chars` characters of `text` on one line.
pub(super) fn shorten(text: &str, chars: usize) -> String {
    let mut line = String::new();
    let mut count = 0;
    for word in text.split_whitespace() {
        if count > 0 {
            line.push(' ');
            count += 1;
        }
        for c in word.chars() {
            if count >= chars {
                line.truncate(line.trim_end().len());
                line.push('…');
                return line;
            }
            line.push(c);
            count += 1;
        }
    }
    line
}

/// `text` on one line of about `chars` characters. A longer one keeps its end as well as its
/// start: what a message asks for often stands below what was pasted into it, and a reply
/// ends with its outcome or with a question, which a short answer then refers to.
pub(super) fn ends(text: &str, chars: usize) -> String {
    let line = shorten(text, usize::MAX);
    let length = line.chars().count();
    if length <= chars {
        return line;
    }
    let back = chars / 3;
    let at = |n: usize| line.char_indices().nth(n).map_or(line.len(), |(at, _)| at);
    let (start, end) = (&line[..at(chars - back)], &line[at(length - back)..]);
    format!("{}… …{}", start.trim_end(), end.trim_start())
}

/// What a folded round keeps of the model's own text, labelled `note:N`. A long note
/// keeps its start; `recall note:N` returns all of it.
pub(super) fn note(index: usize, text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let kept = head(text, NOTE_BYTES);
    Some(if kept.len() < text.len() {
        format!(
            "[note:{index}] {kept}… [{} more bytes: recall note:{index}]",
            text.len() - kept.len()
        )
    } else {
        format!("[note:{index}] {kept}")
    })
}

/// The line of one call. None for `recall`, which only repeats what has its own line.
pub(super) fn label(index: usize, call: &ToolCall, output: &str) -> Option<String> {
    if call.name == "recall" {
        return None;
    }
    let args: Value = serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
    let result: Value = serde_json::from_str(output).unwrap_or(Value::Null);
    let mut line = format!("[tool:{index}] {}", call.name);
    let subject = subject(&call.name, &args, &result);
    if !subject.is_empty() {
        line.push(' ');
        line.push_str(&subject);
    }
    let outcome = outcome(&call.name, &args, &result, output);
    if !outcome.is_empty() {
        line.push_str(" -> ");
        line.push_str(&outcome);
    }
    line.push_str(&lasting(&call.name, &result, index));
    Some(line)
}

fn short(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|text| !text.trim().is_empty())
        .map(|text| shorten(text, SUBJECT_CHARS))
}

/// What the call was about.
fn subject(name: &str, args: &Value, result: &Value) -> String {
    let path = || short(&args["path"]).unwrap_or_default();
    let quoted = |value: &Value| short(value).map_or(String::new(), |text| format!("\"{text}\""));
    let within = |mut line: String| {
        if let Some(path) = short(&args["path"]).filter(|path| path != ".") {
            line.push_str(&format!(" in {path}"));
        }
        if let Some(glob) = short(&args["glob"]) {
            line.push_str(&format!(" ({glob})"));
        }
        line
    };
    match name {
        "run_command" | "start_process" => {
            let mut line = short(&args["command"]).map_or(String::new(), |c| format!("`{c}`"));
            if let Some(folder) = short(&args["working_directory"]).filter(|f| f != ".") {
                line.push_str(&format!(" in {folder}"));
            }
            line
        }
        "read_file" => {
            let lines = result["content"]
                .as_str()
                .map(|text| text.split('\n').count() as u64);
            let (start, total) = (
                result["start_line"].as_u64(),
                result["total_lines"].as_u64(),
            );
            match (start, lines, total) {
                (Some(1), Some(lines), Some(total)) if lines >= total => {
                    format!("{} ({total} lines)", path())
                }
                (Some(start), Some(lines), Some(total)) => format!(
                    "{}:{start}-{} of {total}",
                    path(),
                    start + lines.saturating_sub(1)
                ),
                _ => path(),
            }
        }
        "search_files" => within(quoted(&args["pattern"])),
        "glob_files" => within(short(&args["pattern"]).unwrap_or_default()),
        "move_path" | "copy_file" => format!(
            "{} -> {}",
            short(&args["source"]).unwrap_or_default(),
            short(&args["destination"]).unwrap_or_default()
        ),
        "apply_patch" => {
            let paths = changed(name, args, result);
            let mut line = paths.iter().take(4).cloned().collect::<Vec<_>>().join(", ");
            if paths.len() > 4 {
                line.push_str(&format!(" and {} more files", paths.len() - 4));
            }
            line
        }
        "web_search" => quoted(&args["query"]),
        "ask_user" => String::new(),
        "load_skill" | "create_skill" => short(&args["name"]).unwrap_or_default(),
        _ => {
            let known = [
                "path",
                "url",
                "session_id",
                "command",
                "query",
                "pattern",
                "name",
            ]
            .iter()
            .find_map(|key| short(&args[*key]));
            match (known, args) {
                (Some(known), _) => known,
                (None, Value::Object(fields)) if !fields.is_empty() => {
                    shorten(&args.to_string(), SUBJECT_CHARS)
                }
                _ => String::new(),
            }
        }
    }
}

/// What came of the call.
fn outcome(name: &str, args: &Value, result: &Value, output: &str) -> String {
    if let Some(reason) = result["not_run"].as_str() {
        return format!("NOT DONE: {}", shorten(reason, OUTCOME_CHARS));
    }
    if result["action_performed"] == false {
        return "NOT DONE: the folder's rules had to be read first; make the call again".into();
    }
    let error = result.get("error").filter(|error| !error.is_null());
    if name == "run_command" && (result["exit_code"].is_i64() || result["timed_out"] == true) {
        return command_outcome(args["command"].as_str().unwrap_or_default(), result);
    }
    if let Some(error) = error {
        let text = error
            .as_str()
            .map_or_else(|| error.to_string(), str::to_owned);
        return format!("failed: {}", shorten(&text, OUTCOME_CHARS));
    }
    let counted = |count: usize, one: &str, more: &str| {
        format!("{count} {}", if count == 1 { one } else { more })
    };
    // Where nothing was found, a search is only cut by its time: what was asked for may
    // well be there.
    let nothing = |settled: &str| match result["truncated"] == true {
        true => "none found before its time was up".to_owned(),
        false => settled.to_owned(),
    };
    match name {
        "read_file" | "delete_file" | "delete_directory" | "create_directory" | "move_path"
        | "copy_file" => String::new(),
        "search_files" => {
            let (count, places) = places(result);
            if count == 0 {
                return nothing("no matches");
            }
            // One that ran out of time knows of no more; one with further pages knows how
            // many there are.
            let cut = result["truncated"] == true && result["next_offset"].is_null();
            format!("{count}{} in {places}", if cut { "+" } else { "" })
        }
        "glob_files" | "list_directory" => {
            let entries = result["matches"]
                .as_array()
                .or(result["entries"].as_array());
            let entries = entries.map_or(&[][..], Vec::as_slice);
            let total = ["total_entries", "total"]
                .iter()
                .find_map(|key| result[*key].as_u64())
                .map_or(entries.len(), |total| total as usize);
            let names: Vec<&str> = entries
                .iter()
                .filter_map(|e| e.as_str().or(e["path"].as_str()).or(e["name"].as_str()))
                .collect();
            let names = shorten(&names.join(", "), FILES_CHARS);
            if total == 0 {
                nothing("nothing")
            } else {
                format!("{}: {names}", counted(total, "entry", "entries"))
            }
        }
        "write_file" => {
            let lines = args["content"]
                .as_str()
                .map_or(0, |text| text.lines().count());
            let how = if args["append"] == true {
                "added"
            } else {
                "written"
            };
            format!("{} {how}", counted(lines, "line", "lines"))
        }
        "edit_file" | "apply_patch" => {
            let (added, removed) = lines_changed(args, result);
            format!("+{added} -{removed} lines")
        }
        "start_process" | "read_process_output" | "send_process_input" | "stop_process" => {
            let mut line = short(&result["status"]).unwrap_or_default();
            if name == "start_process"
                && let Some(id) = short(&result["session_id"])
            {
                line = format!("{line} as {id}");
            }
            if let Some(code) = result["exit_code"].as_i64() {
                line.push_str(&format!(", exit {code}"));
            }
            line
        }
        "fetch_url" => {
            let text = result["content"].as_str().or(result["text"].as_str());
            let size = text.map_or(0, |text| text.chars().count());
            let mut line = short(&result["title"]).map_or(String::new(), |t| format!("\"{t}\", "));
            line.push_str(&match result["next_start"].as_u64() {
                Some(next) => format!("up to character {next} of {}", result["total_chars"]),
                None => format!("{size} characters"),
            });
            line
        }
        "web_search" => {
            let found = result["results"].as_array().map_or(&[][..], Vec::as_slice);
            let titles: Vec<&str> = found.iter().filter_map(|r| r["title"].as_str()).collect();
            format!(
                "{}: {}",
                counted(found.len(), "result", "results"),
                shorten(&titles.join("; "), OUTCOME_CHARS)
            )
        }
        "ask_user" => answers(args, result),
        "load_skill" => String::new(),
        _ if output.chars().count() <= OUTCOME_CHARS => shorten(output, OUTCOME_CHARS),
        _ => format!("{} bytes", output.len()),
    }
}

/// How a command ended, and the line of its output that says most about it.
fn command_outcome(command: &str, result: &Value) -> String {
    let text = |key: &str| result[key].as_str().unwrap_or_default();
    let (stdout, stderr) = (text("stdout"), text("stderr"));
    let code = result["exit_code"].as_i64();
    let mut line = match code {
        _ if result["timed_out"] == true => "timed out".to_owned(),
        Some(code) => format!("exit {code}"),
        None => "stopped".to_owned(),
    };
    let failed = code != Some(0);
    let mut said = stderr
        .lines()
        .chain(stdout.lines())
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let all = said.clone().count();
    let telling = if all <= 3 && stdout.len() + stderr.len() <= OUTCOME_CHARS {
        said.collect::<Vec<_>>().join(" | ")
    } else if failed {
        let error = said.find(|line| names_an_error(line));
        // What sums the output up is last: of the errors, or else of the rest.
        let last = [stderr, stdout]
            .into_iter()
            .filter_map(|text| text.lines().map(str::trim).rfind(|line| !line.is_empty()))
            .find(|last| Some(*last) != error);
        match (error, last) {
            (Some(error), Some(last)) => format!(
                "{} … {}",
                shorten(error, OUTCOME_CHARS * 5 / 8),
                shorten(last, OUTCOME_CHARS * 3 / 8)
            ),
            (Some(line), None) | (None, Some(line)) => line.to_owned(),
            (None, None) => String::new(),
        }
    } else {
        let last = stdout.lines().map(str::trim).rfind(|line| !line.is_empty());
        let last = last
            .filter(|line| sums_up(line))
            .map(|l| format!(", ending \"{l}\""));
        format!("{all} lines{}", last.unwrap_or_default())
    };
    if !telling.is_empty() {
        line.push_str(": ");
        line.push_str(&shorten(&telling, OUTCOME_CHARS + 20));
    }
    let named = files_named(&[stdout, stderr], |file| {
        command.contains(file) || line.contains(file)
    });
    if !named.is_empty() {
        line.push_str("; files: ");
        line.push_str(&named);
    }
    line
}

/// The files an output names that are not `known`, in its order: a word with a folder
/// and an ending, as in `src/main.rs:12:5`, or a line that is nothing but a file's name.
fn files_named(texts: &[&str], known: impl Fn(&str) -> bool) -> String {
    let mut files: Vec<&str> = Vec::new();
    let mut size = 0;
    let mut more = 0;
    for line in texts.iter().flat_map(|text| text.lines()) {
        let line = line.trim();
        let words = line.split(|c: char| c.is_whitespace() || "\"'`()[]{}<>,;:|=*".contains(c));
        for word in words {
            let word = word.trim_end_matches('.');
            let name = word.rsplit(['/', '\\']).next().unwrap_or_default();
            let folder = name.len() < word.len();
            let ending = name.rsplit_once('.').is_some_and(|(stem, ending)| {
                !stem.is_empty()
                    && (1..=8).contains(&ending.len())
                    && ending.starts_with(|c: char| c.is_ascii_alphabetic())
                    && ending.chars().all(|c| c.is_ascii_alphanumeric())
            });
            // What follows the colon of an address is no path on this computer.
            if !ending
                || word.starts_with("//")
                || !(folder || word.len() == line.len())
                || word.len() > SUBJECT_CHARS
                || files.contains(&word)
                || known(word)
            {
                continue;
            }
            if size + word.len() > FILES_CHARS {
                more += 1;
                if more > 999 {
                    break;
                }
                continue;
            }
            size += word.len() + 2;
            files.push(word);
        }
    }
    let mut named = files.join(", ");
    if more > 0 && !files.is_empty() {
        named.push_str(", …");
    }
    named
}

/// Whether a line of a failed command's output names what went wrong.
fn names_an_error(line: &str) -> bool {
    let lower = line.to_lowercase();
    [
        "error",
        "failed",
        "panicked",
        "fatal",
        "cannot ",
        "not found",
        "exception",
    ]
    .iter()
    .any(|word| lower.contains(word))
        && !["0 error", "no error", "0 failed", "error:0", "errors: 0"]
            .iter()
            .any(|none| lower.contains(none))
}

/// Whether the last line of a command that went well sums it up, as a test run's does,
/// rather than being the last of whatever it printed.
fn sums_up(line: &str) -> bool {
    let lower = line.to_lowercase();
    line.chars().count() <= OUTCOME_CHARS
        && [
            "passed", "failed", "ok", "success", "finished", "complete", "done", "warning",
            "error", "tests", "built", "total", "通过", "失败", "成功", "完成",
        ]
        .iter()
        .any(|word| lower.contains(word))
}

/// How many matches a search gave and where: files with the lines of their matches.
fn places(result: &Value) -> (usize, String) {
    let matches = result["matches"].as_array().map_or(&[][..], Vec::as_slice);
    let mut files: Vec<(String, Vec<String>)> = Vec::new();
    for entry in matches {
        // An entry is an object, or a line as grep prints it.
        let (path, line) = match entry.as_str() {
            Some(text) => {
                let mut parts = text.splitn(3, ':');
                let path = parts.next().unwrap_or_default().to_owned();
                let line = parts.next().filter(|n| n.parse::<usize>().is_ok());
                (path, line.map(str::to_owned))
            }
            None => (
                entry["path"].as_str().unwrap_or_default().to_owned(),
                entry["line"].as_u64().map(|line| line.to_string()),
            ),
        };
        let at = match files.iter().position(|(known, _)| *known == path) {
            Some(at) => at,
            None => {
                files.push((path, Vec::new()));
                files.len() - 1
            }
        };
        files[at].1.extend(line);
    }
    let count = result["total_matches"]
        .as_u64()
        .map_or(matches.len(), |total| total as usize);
    let mut shown = String::new();
    for (i, (path, lines)) in files.iter().enumerate() {
        let mut place = path.clone();
        if !lines.is_empty() {
            let more = if lines.len() > 4 { ",…" } else { "" };
            let first = lines.iter().take(4).cloned().collect::<Vec<_>>().join(",");
            place.push_str(&format!(":{first}{more}"));
        }
        if i > 0 && shown.len() + place.len() > FILES_CHARS {
            shown.push_str(&format!(" and {} more files", files.len() - i));
            break;
        }
        if i > 0 {
            shown.push(' ');
        }
        shown.push_str(&shorten(&place, OUTCOME_CHARS));
    }
    (count, shown)
}

/// Lines an edit added and removed, as its result says or its texts show.
fn lines_changed(args: &Value, result: &Value) -> (usize, usize) {
    let told = |key: &str| result[key].as_u64().map(|n| n as usize);
    if let (Some(added), Some(removed)) = (told("lines_added"), told("lines_removed")) {
        return (added, removed);
    }
    let lines = |value: &Value| value.as_str().map_or(0, |text| text.lines().count());
    let edits = args["edits"]
        .as_array()
        .map_or(std::slice::from_ref(args), Vec::as_slice);
    edits.iter().fold((0, 0), |(added, removed), edit| {
        let (old, new) = (&edit["old_text"], &edit["new_text"]);
        // Lines kept at either end of the text are no change.
        let same = match (old.as_str(), new.as_str()) {
            (Some(old), Some(new)) => {
                let front = old
                    .lines()
                    .zip(new.lines())
                    .take_while(|(a, b)| a == b)
                    .count();
                let (old, new) = (old.lines().skip(front), new.lines().skip(front));
                let (old, new): (Vec<_>, Vec<_>) = (old.collect(), new.collect());
                let pairs = old.iter().rev().zip(new.iter().rev());
                front + pairs.take_while(|(a, b)| a == b).count()
            }
            _ => 0,
        };
        (
            added + lines(new).saturating_sub(same),
            removed + lines(old).saturating_sub(same),
        )
    })
}

/// The user's answers beside the questions they answer.
fn answers(args: &Value, result: &Value) -> String {
    if result["skipped"] == true {
        return "the user skipped the questions".into();
    }
    let questions = result["questions"]
        .as_array()
        .or(args["questions"].as_array());
    let question = |id: &Value| {
        questions
            .into_iter()
            .flatten()
            .find(|question| question["id"] == *id)
            .and_then(|question| question["question"].as_str())
            .unwrap_or_default()
    };
    let said: Vec<String> = result["answers"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|answer| {
            let mut parts: Vec<&str> = answer["selected"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            parts.extend(
                answer["text"]
                    .as_str()
                    .filter(|text| !text.trim().is_empty()),
            );
            format!(
                "{} {}",
                question(&answer["id"]),
                Value::from(parts.join("; "))
            )
        })
        .collect();
    head(&said.join(" / "), LASTING_BYTES / 2).to_owned()
}

/// What a call brought that still applies after its round is folded, in full.
fn lasting(name: &str, result: &Value, index: usize) -> String {
    let mut kept = String::new();
    let mut keep = |title: String, text: &str| {
        let shown = super::shown::clip(text, LASTING_BYTES, &format!("tool:{index}"));
        kept.push_str(&format!(
            "\n{title}, still in force:\n{}\n",
            shown.trim_end()
        ));
    };
    if name == "load_skill" && result.get("error").is_none() {
        let text = ["content", "instructions"]
            .iter()
            .find_map(|key| result[*key].as_str());
        if let Some(text) = text {
            keep("Its instructions".into(), text);
        }
    }
    for rules in result["folder_rules"].as_array().into_iter().flatten() {
        if let Some(text) = rules["text"].as_str() {
            let folder = rules["folder"].as_str().unwrap_or(".");
            keep(format!("Rules of the folder {folder}"), text);
        }
    }
    if result["status"] == "instructions_loaded"
        && let Some(text) = result["instructions"].as_str()
    {
        keep("Rules of the folder".into(), text);
    }
    kept
}

/// The files a call changed, as the workspace names them; none when it failed.
pub(super) fn changed(name: &str, args: &Value, result: &Value) -> Vec<String> {
    let undone = result.get("error").is_some_and(|error| !error.is_null())
        || result.get("not_run").is_some()
        || result["action_performed"] == false;
    let mut paths: Vec<String> = Vec::new();
    let mut add = |value: &Value| {
        if let Some(path) = value.as_str().or(value["path"].as_str())
            && !path.is_empty()
            && !paths.iter().any(|known| known == path)
        {
            paths.push(path.to_owned());
        }
    };
    if name == "run_command" {
        // A command that ended with an error may have changed files all the same.
        for key in ["changed_paths", "files_created", "files_changed"] {
            result[key]
                .as_array()
                .into_iter()
                .flatten()
                .for_each(&mut add);
        }
        return paths;
    }
    if undone {
        return paths;
    }
    match name {
        "write_file" | "edit_file" | "delete_file" | "delete_directory" => add(&args["path"]),
        "move_path" => {
            add(&args["source"]);
            add(&args["destination"]);
        }
        "copy_file" => add(&args["destination"]),
        "apply_patch" => {
            for key in ["patched_files", "files"] {
                for file in result[key].as_array().into_iter().flatten() {
                    add(&file["moved_from"]);
                    add(file);
                }
            }
            args["edits"]
                .as_array()
                .into_iter()
                .flatten()
                .for_each(&mut add);
        }
        _ => {}
    }
    paths
}

/// The names of the files a call read, changed or named in a command, without their
/// folders: what tells whether later work goes on with the same files.
pub(super) fn files(name: &str, args: &Value, result: &Value) -> Vec<String> {
    let mut names = Vec::new();
    let mut add = |path: &str| {
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
        if name.len() > 2 && !names.iter().any(|known| known == name) {
            names.push(name.to_owned());
        }
    };
    if matches!(
        name,
        "read_file" | "view_image" | "write_file" | "edit_file"
    ) {
        args["path"].as_str().into_iter().for_each(&mut add);
    }
    changed(name, args, result)
        .iter()
        .for_each(|path| add(path));
    if let Some(command) = args["command"].as_str() {
        command
            .split(|c: char| c.is_whitespace() || "\"'`;|&<>()=,".contains(c))
            .filter(|word| is_file_name(word))
            .take(32)
            .for_each(&mut add);
    }
    names
}

/// Whether a word is the name of a file: it ends in a short extension.
fn is_file_name(word: &str) -> bool {
    word.rsplit_once('.').is_some_and(|(stem, extension)| {
        (1..=5).contains(&extension.len())
            && extension.starts_with(|c: char| c.is_ascii_alphabetic())
            && extension.bytes().all(|b| b.is_ascii_alphanumeric())
            && stem.ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '-')
    })
}
