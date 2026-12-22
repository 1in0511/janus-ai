use super::*;

/// What a call comes to: the tool that runs, its arguments and what is told of them.
fn read(name: &str, args: Value) -> Result<(String, Value, String), String> {
    let mut notes = Vec::new();
    let (tool, mut args) = match meant(name, &args, true) {
        Some(meant) => {
            notes = meant.notes;
            (meant.tool.to_owned(), meant.args)
        }
        None => (name.to_owned(), args),
    };
    // What was read as meant once is not read otherwise when it is run.
    assert!(meant(&tool, &args, true).is_none(), "{tool} {args}");
    let known = catalog::get(&tool).ok_or("no such tool")?;
    check(known, &mut args, &mut notes)?;
    Ok((tool, args, notes.join(" ")))
}

const PATCH: &str = "*** Begin Patch\n*** Update File: a.rs\n@@\n-x\n+y\n*** End Patch";

/// Calls as other agents' tools shape them, and as models get them wrong, each with the
/// call that runs and what its result tells of the difference.
#[test]
fn calls_shaped_for_other_agents_run_as_the_tool_that_was_meant() {
    let content = "fn main() {}\n";
    for (name, args, tool, runs, told) in [
        (
            "Read",
            json!({"file_path":"a.rs","offset":10,"limit":20}),
            "read_file",
            json!({"path":"a.rs","start_line":10,"line_count":20}),
            "Read is read_file here.",
        ),
        (
            "Bash",
            json!({"command":"ls","description":"List files","timeout":60000}),
            "run_command",
            json!({"command":"ls","timeout_ms":60000}),
            "Bash is run_command here. Ignored: description. run_command takes command, timeout_ms?, working_directory?.",
        ),
        (
            "functions.exec_command",
            json!({"cmd":"cargo test","workdir":"app","yield_time_ms":1000,"max_output_tokens":2000}),
            "run_command",
            json!({"command":"cargo test","working_directory":"app"}),
            "exec_command is run_command here. Ignored: max_output_tokens, yield_time_ms. run_command takes command, timeout_ms?, working_directory?.",
        ),
        (
            "shell",
            json!({"command":["bash","-lc","ls -la"],"workdir":".","timeout_ms":1000}),
            "run_command",
            json!({"command":"bash -lc 'ls -la'","working_directory":".","timeout_ms":1000}),
            "shell is run_command here.",
        ),
        (
            "run_terminal_cmd",
            json!({"command":"npm run dev","is_background":true,"explanation":"serve"}),
            "start_process",
            json!({"command":"npm run dev"}),
            "run_terminal_cmd is run_command here. A command in the background is start_process here; read_process_output reads what it prints. Ignored: explanation. start_process takes command, working_directory?.",
        ),
        (
            "run_command",
            json!({"command":"make","run_in_background":false}),
            "run_command",
            json!({"command":"make"}),
            "",
        ),
        (
            "run_command",
            json!({"command":"make","timeout":90}),
            "run_command",
            json!({"command":"make","timeout_ms":90000}),
            "timeout was taken as seconds: timeout_ms 90000.",
        ),
        (
            "Grep",
            json!({"pattern":"fn \\w+","path":"src","glob":"*.rs","output_mode":"content","-i":true,"-n":true,"-A":2,"-B":4,"head_limit":50}),
            "search_files",
            json!({"pattern":"fn \\w+","path":"src","glob":"*.rs","regex":true,"case_insensitive":true,"context_lines":4,"limit":50}),
            "Grep is search_files here.",
        ),
        (
            "grep_search",
            json!({"query":"a.b","isRegexp":false,"includePattern":"**/*.ts"}),
            "search_files",
            json!({"pattern":"a.b","regex":false,"glob":"**/*.ts"}),
            "grep_search is search_files here.",
        ),
        (
            "Edit",
            json!({"file_path":"a.rs","old_string":"x","new_string":"y","replace_all":false}),
            "edit_file",
            json!({"path":"a.rs","old_text":"x","new_text":"y","replace_all":false}),
            "Edit is edit_file here.",
        ),
        (
            "MultiEdit",
            json!({"file_path":"a.rs","edits":[{"old_string":"x","new_string":"y"},{"old_string":"b","new_string":"c","replace_all":"true"}]}),
            "apply_patch",
            json!({"edits":[{"path":"a.rs","old_text":"x","new_text":"y"},{"path":"a.rs","old_text":"b","new_text":"c","replace_all":true}]}),
            "MultiEdit is apply_patch here.",
        ),
        (
            "edit_file",
            json!({"path":"a.rs","edits":"[{\"oldText\":\"x\",\"newText\":\"y\"}]"}),
            "apply_patch",
            json!({"edits":[{"path":"a.rs","old_text":"x","new_text":"y"}]}),
            "",
        ),
        (
            "apply_patch",
            json!({"path":"a.rs","old_text":"x","new_text":"y"}),
            "apply_patch",
            json!({"edits":[{"path":"a.rs","old_text":"x","new_text":"y"}]}),
            "",
        ),
        (
            "apply_patch",
            json!({"path":"src","edits":[{"path":"a.rs","old_text":"x","new_text":"y"}]}),
            "apply_patch",
            json!({"edits":[{"path":"a.rs","old_text":"x","new_text":"y"}]}),
            "Ignored: path. apply_patch takes edits?, patch?.",
        ),
        (
            "apply_patch",
            json!({"input":PATCH,"explanation":"why"}),
            "apply_patch",
            json!({"patch":PATCH}),
            "Ignored: explanation. apply_patch takes edits?, patch?.",
        ),
        (
            "apply_patch",
            json!({"edits":PATCH.replace('\n', "\\n")}),
            "apply_patch",
            json!({"patch":PATCH}),
            "",
        ),
        (
            "shell",
            json!({"command":["apply_patch",PATCH],"workdir":"."}),
            "apply_patch",
            json!({"patch":PATCH}),
            "shell is run_command here. apply_patch is a tool of its own here, not a command.",
        ),
        (
            "shell",
            json!({"command":["bash","-lc",format!("apply_patch <<'EOF'\n{PATCH}\nEOF\n")],"justification":"x"}),
            "apply_patch",
            json!({"patch":PATCH}),
            "shell is run_command here. apply_patch is a tool of its own here, not a command.",
        ),
        // More than a patch is a command, and so is one for another folder.
        (
            "run_command",
            json!({"command":format!("apply_patch <<'EOF'\n{PATCH}\nEOF\nmake")}),
            "run_command",
            json!({"command":format!("apply_patch <<'EOF'\n{PATCH}\nEOF\nmake")}),
            "",
        ),
        (
            "run_command",
            json!({"command":format!("apply_patch <<EOF\n{PATCH}\nEOF"),"working_directory":"app"}),
            "run_command",
            json!({"command":format!("apply_patch <<EOF\n{PATCH}\nEOF"),"working_directory":"app"}),
            "",
        ),
        (
            "str_replace_editor",
            json!({"command":"view","path":"a.rs","view_range":[5,9]}),
            "read_file",
            json!({"path":"a.rs","start_line":5,"line_count":5}),
            "str_replace_editor is read_file here.",
        ),
        (
            "str_replace_based_edit_tool",
            json!({"command":"view","path":"a.rs","view_range":[5,-1]}),
            "read_file",
            json!({"path":"a.rs","start_line":5}),
            "str_replace_based_edit_tool is read_file here.",
        ),
        (
            "str_replace_editor",
            json!({"command":"create","path":"a.rs","file_text":content}),
            "write_file",
            json!({"path":"a.rs","content":content}),
            "str_replace_editor is write_file here.",
        ),
        (
            "str_replace_editor",
            json!({"command":"str_replace","path":"a.rs","old_str":"x"}),
            "edit_file",
            json!({"path":"a.rs","old_text":"x","new_text":""}),
            "str_replace_editor is edit_file here.",
        ),
        (
            "Write",
            json!({"file_path":"a.rs","content":content}),
            "write_file",
            json!({"path":"a.rs","content":content}),
            "Write is write_file here.",
        ),
        (
            "write_file",
            json!({"path":"a.txt","content":content,"mode":"append","description":"x"}),
            "write_file",
            json!({"path":"a.txt","content":content,"append":true}),
            "Ignored: description. write_file takes path, content, append?, line_endings?.",
        ),
        (
            "write_file",
            json!({"path":"a.json","content":{"b":[1],"a":true}}),
            "write_file",
            json!({"path":"a.json","content":"{\n  \"a\": true,\n  \"b\": [\n    1\n  ]\n}\n"}),
            "content was JSON, not text: it was written indented, with its keys sorted.",
        ),
        (
            "Glob",
            json!({"pattern":"**/*.rs","path":null}),
            "glob_files",
            json!({"pattern":"**/*.rs"}),
            "Glob is glob_files here.",
        ),
        (
            "LS",
            json!({"path":"src","ignore":["target"]}),
            "list_directory",
            json!({"path":"src"}),
            "LS is list_directory here. Ignored: ignore. list_directory takes offset?, path?.",
        ),
        (
            "WebFetch",
            json!({"url":"https://example.com/","prompt":"What is it?"}),
            "fetch_url",
            json!({"url":"https://example.com/"}),
            "WebFetch is fetch_url here. Ignored: prompt. fetch_url takes url, start?.",
        ),
        (
            "read_file",
            json!({"path":"a.rs","start_line":0,"end_line":"40"}),
            "read_file",
            json!({"path":"a.rs","line_count":40}),
            "start_line 0 was left out; the default applies.",
        ),
        (
            "run_command",
            json!({"command":404,"timeout_ms":900000}),
            "run_command",
            json!({"command":"404","timeout_ms":600000}),
            "timeout_ms is 600000, the most it can be, not 900000.",
        ),
        (
            "write_stdin",
            json!({"session_id":3,"chars":"","yield_time_ms":50000}),
            "read_process_output",
            json!({"session_id":"3","wait_ms":10000}),
            "write_stdin is send_process_input here. wait_ms is 10000, the most it can be, not 50000.",
        ),
        (
            "KillShell",
            json!({"shell_id":"term-1"}),
            "stop_process",
            json!({"session_id":"term-1"}),
            "KillShell is stop_process here.",
        ),
        (
            "AskUserQuestion",
            json!({"questions":[{"question":"Which?","header":"DB","multiSelect":true,"options":[{"label":"A","description":"fast"},{"label":"B"}]}]}),
            "ask_user",
            json!({"questions":[{"id":"q1","question":"Which?","multiple":true,"options":["A: fast","B"]}]}),
            "AskUserQuestion is ask_user here. Ignored: questions[0].header. ask_user takes questions.",
        ),
        (
            "ask_user",
            json!({"question":"Which?","choices":["A","B"]}),
            "ask_user",
            json!({"questions":[{"id":"q1","question":"Which?","options":["A","B"]}]}),
            "",
        ),
        (
            "ask_user",
            json!({"questions":["Which?","Where?"]}),
            "ask_user",
            json!({"questions":[{"id":"q1","question":"Which?"},{"id":"q2","question":"Where?"}]}),
            "",
        ),
    ] {
        assert_eq!(
            read(name, args.clone()),
            Ok((tool.to_owned(), runs, told.to_owned())),
            "{name} {args}"
        );
    }
}

/// Calls that cannot be read as meant, each with what is said of it.
#[test]
fn a_call_that_cannot_run_says_everything_that_is_wrong_with_it_at_once() {
    crate::i18n::english_on_this_thread(true);
    let long = "secret ".repeat(1000);
    let because = "The call did not run because of its arguments: ";
    for (name, args, told) in [
        (
            "write_file",
            json!({"path":"a.txt"}),
            "content is missing. write_file takes path, content, append?, line_endings?",
        ),
        (
            "write_file",
            json!({"path":{"a":1},"content":[long],"line_endings":"unix"}),
            "content: expected text, got a list; line_endings: expected one of lf, crlf, got \"unix\"; path: expected text, got an object. write_file takes path, content, append?, line_endings?",
        ),
        (
            "read_file",
            json!({"path":"a.txt","start_line":"two","line_count":long}),
            "line_count: expected a whole number, got 7000 characters of text; start_line: expected a whole number, got \"two\". read_file takes path, line_count?, line_offset?, start_line?",
        ),
        (
            "apply_patch",
            json!({"edits":[{"path":"a","old_text":"x","new_text":"y"},{"path":"a","old_text":[],"note":1},"x",{"path":"a"}]}),
            "edits[1].old_text: expected text, got a list; edits[1].new_text is missing; edits[2]: expected an object, got \"x\"; 2 more; edits[1].note not known. each of edits takes path, old_text, new_text, replace_all?",
        ),
        (
            "apply_patch",
            json!({"edits":[]}),
            "edits: expected at least 1, got fewer. apply_patch takes edits?, patch?",
        ),
        (
            "apply_patch",
            json!({"input":"make it faster"}),
            "patch or edits is missing; input not known. apply_patch takes edits?, patch?",
        ),
        (
            "apply_patch",
            json!({"patch":PATCH,"edits":[{"path":"a","old_text":"x","new_text":"y"}]}),
            "give either patch or edits, not both. apply_patch takes edits?, patch?",
        ),
        (
            "run_command",
            json!({"command":"make","env":{"CC":"clang"},"stdin":"y"}),
            "env: set variables in the command itself, as in NAME=value command; stdin: give the input in the command, as in command <<'EOF', or use start_process and send_process_input. run_command takes command, timeout_ms?, working_directory?",
        ),
        (
            "delete_directory",
            json!({"path":"logs","recursive":true,"pattern":"*.log"}),
            "pattern: not an argument here, and without it more might be changed than was meant. delete_directory takes path, recursive?",
        ),
        (
            "write_file",
            json!({"path":"a.txt","content":"x","insert_line":4}),
            "insert_line: not an argument here, and without it more might be changed than was meant. write_file takes path, content, append?, line_endings?",
        ),
        (
            "edit_file",
            json!({"path":"a.txt","old_text":"x","new_text":"y","dry_run":true}),
            "dry_run: there is no trial run, the call would be carried out. edit_file takes path, old_text, new_text, replace_all?",
        ),
        (
            "fetch_url",
            json!({"url":"https://example.com/","method":"POST","body":"x"}),
            "body: pages are only read with GET; for other requests use curl in run_command; method: pages are only read with GET; for other requests use curl in run_command. fetch_url takes url, start?",
        ),
    ] {
        assert_eq!(
            read(name, args.clone()),
            Err(format!("{because}{told}")),
            "{name} {args}"
        );
    }
    // Arguments marked as unreadable stay marked, for the tool that was called.
    let marked = json!({super::super::UNREADABLE: "{\"input\": \"", super::super::CUT: true});
    assert!(meant("send_process_input", &marked, true).is_none());
    let write = meant("Write", &marked, true).unwrap();
    assert_eq!((write.tool, write.args), ("write_file", marked));
    // A name that could mean several tools runs none of them.
    for name in [
        "search",
        "open",
        "delete",
        "execute",
        "read",
        "str_replace_editor",
    ] {
        let runs = meant(name, &json!({"command":"undo_edit"}), true).is_some();
        assert_eq!(runs, name == "read", "{name}");
    }
    // Nor does a shell's where commands run in another one.
    assert!(meant("Bash", &json!({"command":"ls"}), false).is_none());
    assert!(meant("shell", &json!({"command":"ls"}), false).is_some());
    assert_eq!(counterpart("Bash"), Some("run_command"));
}

#[test]
fn grep_asks_for_files_alone_once_the_search_can_give_them() {
    let fields = |value: Value| value.as_object().unwrap().clone();
    let given = json!({"pattern":"x","output_mode":"files_with_matches"});
    let mut kept = fields(given.clone());
    ripgrep(&mut kept, false);
    assert_eq!(kept["output_mode"], "files_with_matches");
    let mut taken = fields(given);
    ripgrep(&mut taken, true);
    assert_eq!(
        Value::Object(taken),
        json!({"pattern":"x","regex":true,"output":"files"})
    );
}
