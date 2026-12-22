use super::*;
use crate::inference::tests::support::{scripted_service, set_protocol};

fn call(name: &str, args: Value) -> String {
    json!({"choices":[{"message":{"tool_calls":[{"id":format!("c-{}", args),"type":"function",
        "function":{"name":name,"arguments":args.to_string()}}]},"finish_reason":"tool_calls"}]})
    .to_string()
}

/// One model turn that says `text` and calls every tool in `calls` at once.
fn calls(text: &str, calls: &[(&str, Value)]) -> String {
    let calls: Vec<Value> = calls
        .iter()
        .map(|(name, args)| {
            json!({"id":format!("c-{name}-{args}"),"type":"function",
            "function":{"name":name,"arguments":args.to_string()}})
        })
        .collect();
    json!({"choices":[{"message":{"content":text,"tool_calls":calls},"finish_reason":"tool_calls"}]})
        .to_string()
}

fn answer(text: &str) -> String {
    json!({"choices":[{"message":{"content":text},"finish_reason":"stop"}]}).to_string()
}

/// Request bodies the scripted server received, decoded.
fn bodies(requests: &[String]) -> Vec<Value> {
    requests
        .iter()
        .map(|r| serde_json::from_str(r.split_once("\r\n\r\n").unwrap().1).unwrap())
        .collect()
}

fn drive(
    script: Vec<String>,
    transcript: Vec<Message>,
    files: &[(&str, &str)],
) -> (Result<String, String>, Vec<Value>) {
    drive_model("fixture", script, transcript, files)
}

fn drive_model(
    model: &str,
    script: Vec<String>,
    transcript: Vec<Message>,
    files: &[(&str, &str)],
) -> (Result<String, String>, Vec<Value>) {
    let (result, sent, _) = drive_recorded(model, script, transcript, files);
    (result, sent)
}

/// As `drive_model`, with the steps the run recorded.
fn drive_recorded(
    model: &str,
    script: Vec<String>,
    transcript: Vec<Message>,
    files: &[(&str, &str)],
) -> (
    Result<String, String>,
    Vec<Value>,
    Vec<crate::domain::execution::Step>,
) {
    let root = tempfile::tempdir().unwrap();
    for (name, content) in files {
        std::fs::write(root.path().join(name), content).unwrap();
    }
    let workspace = crate::workspace::Workspace::open(root.path()).unwrap();
    let tools = SessionTools::new(workspace.clone());
    let (mut settings, server) = scripted_service(
        script
            .iter()
            .map(|b| ("200 OK", "application/json", b.as_str()))
            .collect(),
    );
    set_protocol(&mut settings, inference::Api::Chat);
    settings.model = model.into();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut steps = Vec::new();
    let result = runtime.block_on(async {
        tools.prepare().await?;
        let prepared = crate::agent::context::prepare_messages(
            &settings,
            &transcript,
            Some(&workspace),
            Some(&tools),
        )?;
        let mut reporter = Reporter::new(|step| step.record(&mut steps));
        let mut out = String::new();
        run(
            &settings,
            &prepared,
            &transcript,
            &tools,
            None,
            &mut reporter,
            // The last round's text: what earlier rounds said ends at the paragraph
            // break the loop writes after them.
            &mut |reply| match reply {
                super::Reply::Text(text) if text == "\n\n" => out.clear(),
                reply => crate::agent::session_fixture::apply(&mut out, reply),
            },
        )
        .await
        .map(|()| out)
    });
    (result, bodies(&server.join().unwrap()), steps)
}

fn messages_of(body: &Value) -> Vec<Value> {
    body["messages"].as_array().cloned().unwrap_or_default()
}

fn tool_results(body: &Value) -> Vec<String> {
    messages_of(body)
        .iter()
        .filter(|m| m["role"] == "tool")
        .filter_map(|m| m["content"].as_str().map(str::to_owned))
        .collect()
}

/// The folded-label block of a request body, if any. It ends the message of the request.
fn labels(body: &Value) -> Option<String> {
    messages_of(body)
        .iter()
        .filter_map(|m| m["content"].as_str())
        .find_map(|c| {
            c.find("Earlier tool calls in this request")
                .map(|at| &c[at..])
        })
        .map(str::to_owned)
}

#[test]
fn a_short_task_keeps_every_result_inline_including_parallel_calls() {
    // Five reads in one round, then two more rounds: far below the frame budget, so
    // nothing may fold, and no result of the parallel round may be skipped.
    let files: Vec<(String, String)> = (0..5)
        .map(|i| (format!("f{i}.txt"), format!("CONTENT_{i}\n")))
        .collect();
    let file_refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(n, c)| (n.as_str(), c.as_str()))
        .collect();
    let parallel: Vec<(&str, Value)> = (0..5)
        .map(|i| ("read_file", json!({"path":format!("f{i}.txt")})))
        .collect();
    let script = vec![
        calls("", &parallel),
        call("list_directory", json!({"path":"."})),
        call("read_file", json!({"path":"f0.txt"})),
        answer("done"),
    ];
    let (result, sent) = drive(
        script,
        vec![Message::text(Role::User, "read them")],
        &file_refs,
    );
    assert_eq!(result.unwrap(), "done");
    let round_two = sent[1].to_string();
    for i in 0..5 {
        assert!(round_two.contains(&format!("CONTENT_{i}")), "{round_two}");
    }
    let last = &sent[3];
    assert!(labels(last).is_none(), "a short task folded: {last}");
    assert_eq!(tool_results(last).len(), 7);
}

#[test]
fn a_picture_on_the_request_does_not_fold_its_rounds() {
    // A 400 KB screenshot is about 533 KB of base64: counted as text it would take
    // more than the whole frame, and every round would fold at once.
    use base64::Engine;
    let mut picture = base64::engine::general_purpose::STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=")
        .unwrap();
    picture.resize(400_000, 0);
    let mut request = Message::text(Role::User, "fix what the screenshot shows");
    request
        .attachments
        .push(crate::domain::attachment::Attachment {
            id: "shot".into(),
            name: "shot.png".into(),
            media_type: "image/png".into(),
            byte_len: 400_000,
            path: None,
            data: Some(picture.into()),
        });
    let script = vec![
        call("read_file", json!({"path":"a.txt"})),
        call("read_file", json!({"path":"a.txt","start_line":2})),
        call("list_directory", json!({"path":"."})),
        answer("done"),
    ];
    let (result, sent) = drive(script, vec![request], &[("a.txt", "one\ntwo\n")]);
    assert_eq!(result.unwrap(), "done");
    let last = &sent[3];
    assert!(labels(last).is_none(), "{:?}", labels(last));
    assert_eq!(tool_results(last).len(), 3);
}

#[test]
fn the_same_call_twice_in_one_round_runs_once() {
    let write = json!({"path": "log.txt", "content": "line\n", "append": true});
    let spaced = r#"{ "append": true, "content": "line\n", "path": "log.txt" }"#;
    let round = json!({"choices":[{"message":{"tool_calls":[
        {"id":"c1","type":"function","function":{"name":"write_file","arguments":write.to_string()}},
        {"id":"c2","type":"function","function":{"name":"write_file","arguments":spaced}},
        {"id":"c3","type":"function","function":{"name":"read_file","arguments":json!({"path":"log.txt"}).to_string()}}
    ]},"finish_reason":"tool_calls"}]})
    .to_string();
    let (result, sent) = drive(
        vec![round, answer("done")],
        vec![Message::text(Role::User, "log it")],
        &[],
    );
    assert_eq!(result.unwrap(), "done");
    let results = tool_results(&sent[1]);
    assert_eq!(results.len(), 3, "{results:?}");
    assert!(
        results[1].contains("not_run") && results[1].contains("tool:"),
        "{results:?}"
    );
    // The file was written once.
    assert!(results[2].contains(r#""total_lines":1"#), "{results:?}");
}

/// A repeat runs again once a call in between may have changed what it finds, and
/// input for a process is sent each time it is asked for.
#[test]
fn a_repeat_after_a_change_in_the_same_round_runs_again() {
    let read = json!({"path": "a.txt"}).to_string();
    let edit = json!({"path": "a.txt", "old_text": "old", "new_text": "new"}).to_string();
    let listed = json!({"session_id": "none", "input": "y\n"}).to_string();
    let call = |id: &str, name: &str, arguments: &str| json!({"id": id, "type": "function", "function": {"name": name, "arguments": arguments}});
    let round = json!({"choices":[{"message":{"tool_calls":[
        call("c1", "read_file", &read),
        call("c2", "edit_file", &edit),
        call("c3", "read_file", &read),
        call("c4", "read_file", &read),
        call("c5", "send_process_input", &listed),
        call("c6", "send_process_input", &listed),
    ]},"finish_reason":"tool_calls"}]})
    .to_string();
    let (result, sent) = drive(
        vec![round, answer("done")],
        vec![Message::text(Role::User, "fix it")],
        &[("a.txt", "old\n")],
    );
    assert_eq!(result.unwrap(), "done");
    let results = tool_results(&sent[1]);
    assert_eq!(results.len(), 6, "{results:?}");
    assert!(results[0].contains("old"), "{results:?}");
    assert!(
        results[2].contains("new") && !results[2].contains("not_run"),
        "{results:?}"
    );
    assert!(results[3].contains("not_run"), "{results:?}");
    for sent in &results[4..] {
        assert!(!sent.contains("not_run"), "{results:?}");
    }
}

#[test]
fn parallel_calls_share_one_round_so_it_fits_a_small_window() {
    // Six parallel 400-line reads, about 75 KiB together: more than the default 32K
    // window holds. The latest round is never folded, so its results must shrink to
    // fit instead of failing the request.
    let line = "z".repeat(25);
    let files: Vec<(String, String)> = (0..6)
        .map(|f| {
            let text: String = (1..=400).map(|i| format!("{line} {f}-{i}\n")).collect();
            (format!("m{f}.py"), text)
        })
        .collect();
    let file_refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(n, c)| (n.as_str(), c.as_str()))
        .collect();
    let parallel: Vec<(&str, Value)> = (0..6)
        .map(|f| {
            (
                "read_file",
                json!({"path":format!("m{f}.py"),"line_count":400}),
            )
        })
        .collect();
    let (result, sent) = drive(
        vec![calls("", &parallel), answer("done")],
        vec![Message::text(Role::User, "read all six")],
        &file_refs,
    );
    assert_eq!(result.unwrap(), "done");
    let results = tool_results(&sent[1]);
    assert_eq!(results.len(), 6);
    for (f, shown) in results.iter().enumerate() {
        // Each result kept its shape and the whole lines from its start that fit;
        // reading on starts at the first line left out.
        let page: Value = serde_json::from_str(shown).unwrap();
        assert_eq!(page["total_lines"], 400);
        let content = page["content"].as_str().unwrap();
        assert!(
            content.starts_with(&format!("1: {line} {f}-1")),
            "{content}"
        );
        let kept = content.lines().count();
        assert!(kept < 400, "{kept}");
        assert!(content.ends_with(&format!("{f}-{kept}")), "{content}");
        assert_eq!(page["next_page_arguments"]["start_line"], kept + 1);
        assert!(page["page_cut"].is_string(), "{page}");
    }
}

#[test]
fn parallel_recalls_page_within_the_round_share() {
    // A 60 KiB result recalled six times at once: unbounded pages would put about
    // 360 KiB in one round, which no 32K window holds and which folds away before the
    // model can use it. Each page must fit its share and point at the rest.
    let line = "r".repeat(150);
    let big: String = (1..=400).map(|i| format!("{line}{i}\n")).collect();
    let recalls: Vec<(&str, Value)> = (0..6)
        .map(|i| ("recall", json!({"ref":"tool:0","offset":i * 1000})))
        .collect();
    let (result, sent) = drive(
        vec![
            call("read_file", json!({"path":"big.txt","line_count":400})),
            calls("", &recalls),
            answer("done"),
        ],
        vec![Message::text(Role::User, "read big.txt")],
        &[("big.txt", &big)],
    );
    assert_eq!(result.unwrap(), "done");
    let pages: Vec<Value> = tool_results(&sent[2])
        .iter()
        .filter_map(|r| serde_json::from_str::<Value>(r).ok())
        .filter(|p| p["ref"] == "tool:0")
        .collect();
    assert_eq!(pages.len(), 6);
    let together: usize = pages
        .iter()
        .map(|p| p["content"].as_str().unwrap().len())
        .sum();
    assert!(together <= INLINE_BYTES * 2, "{together}");
    for page in &pages {
        assert!(page["next_offset"].as_u64().is_some(), "{page}");
    }
}

#[test]
fn a_long_task_folds_old_rounds_in_batches_and_stays_bounded() {
    // Thirty reads of a ~16 KiB file on the default 32K window: far more than the
    // frame budget holds. `start_line` varies so each call is a distinct read.
    let line = "x".repeat(150);
    let big: String = (0..100).map(|i| format!("{line}{i}\n")).collect();
    let mut script: Vec<String> = (1..=30)
        .map(|i| {
            calls(
                &format!("NOTE_{i} found nothing yet"),
                &[("read_file", json!({"path":"big.txt","start_line":i}))],
            )
        })
        .collect();
    script.push(answer("done"));
    let (result, sent) = drive(
        script,
        vec![Message::text(Role::User, "read big.txt thirty times")],
        &[("big.txt", &big)],
    );
    assert_eq!(result.unwrap(), "done");
    assert_eq!(sent.len(), 31);

    // Each read succeeded, and a 16 KiB result is inlined whole.
    let first = &tool_results(&sent[1])[0];
    assert!(!first.contains("\"error\""), "read_file failed: {first}");
    assert!(!first.contains("bytes omitted"), "{first}");

    let sizes: Vec<usize> = sent.iter().map(|b| b.to_string().len()).collect();
    // Without folding, thirty results would ride along by round 31.
    let settled = &sizes[10..];
    let (low, high) = (
        *settled.iter().min().unwrap(),
        *settled.iter().max().unwrap(),
    );
    assert!(high < 8 * 16_000, "frame keeps growing: {sizes:?}");
    assert!(high - low < 64_000, "frame does not settle: {sizes:?}");

    // Folding happens in batches: most rounds reuse the previous label block, so the
    // prefix stays unchanged across them.
    let blocks: Vec<Option<String>> = sent.iter().map(labels).collect();
    let changes = blocks.windows(2).filter(|w| w[0] != w[1]).count();
    assert!(changes > 0, "nothing ever folded");
    assert!(changes < 15, "folded every round: {changes}");

    // Old results are labelled, never dropped silently, and what the model wrote
    // beside them survives the fold as its note.
    let last = labels(&sent[30]).unwrap();
    assert!(last.contains("[tool:0] read_file big.txt"), "{last}");
    assert!(last.contains("[note:0] NOTE_1 found nothing yet"), "{last}");
    assert!(sent[30].to_string().contains("recall"));
}

#[test]
fn notes_never_overflow_the_frame_however_many_rounds_fold() {
    // Forty rounds that each write a 2 KiB note: their notes alone are more than the
    // default 32K window holds once folded, so the oldest must fold further instead of
    // failing the request.
    let filler = "n".repeat(2000);
    let mut script: Vec<String> = (0..40)
        .map(|i| {
            calls(
                &format!("NOTE_{i} {filler}"),
                &[("read_file", json!({"path":"a.txt","start_line":i + 1}))],
            )
        })
        .collect();
    script.push(answer("done"));
    let (result, sent) = drive(
        script,
        vec![Message::text(Role::User, "keep notes")],
        &[("a.txt", &"line\n".repeat(50))],
    );
    assert_eq!(result.unwrap(), "done");
    let last = labels(&sent[40]).unwrap();
    assert!(last.contains("folded further to fit"), "{last}");
    assert!(last.starts_with("Earlier tool calls"), "{last}");
    // Rounds folded more recently still keep their notes, by reference.
    assert!(
        last.lines()
            .skip(2)
            .any(|l| l.starts_with("[note:") && l.contains("] NOTE_")),
        "{last}"
    );
    // Going terse happens in batches too, so the prefix rarely moves.
    let blocks: Vec<Option<String>> = sent.iter().map(labels).collect();
    let changes = blocks.windows(2).filter(|w| w[0] != w[1]).count();
    assert!(changes < 20, "refolded every round: {changes}");
}

#[test]
fn a_provider_counting_more_tokens_shrinks_the_frame() {
    // The same thirty reads, once as estimated and once with the provider reporting far
    // more input tokens than the estimate: the frame must fold to fit the real count.
    let line = "x".repeat(150);
    let big: String = (0..100).map(|i| format!("{line}{i}\n")).collect();
    let run = |inflated: bool| {
        let mut script: Vec<String> = (1..=30)
            .map(|i| {
                let mut turn: Value = serde_json::from_str(&calls(
                    "",
                    &[("read_file", json!({"path":"big.txt","start_line":i}))],
                ))
                .unwrap();
                if inflated {
                    turn["usage"] = json!({"prompt_tokens": 1_000_000, "completion_tokens": 1});
                }
                turn.to_string()
            })
            .collect();
        script.push(answer("done"));
        let (result, sent) = drive(
            script,
            vec![Message::text(Role::User, "read big.txt thirty times")],
            &[("big.txt", &big)],
        );
        assert_eq!(result.unwrap(), "done");
        sent[10..]
            .iter()
            .map(|b| b.to_string().len())
            .max()
            .unwrap()
    };
    let (estimated, counted) = (run(false), run(true));
    assert!(counted < estimated * 3 / 4, "{counted} vs {estimated}");
}

#[test]
fn a_note_is_recalled_whole_and_found_by_search() {
    // A note longer than a folded round keeps: its end is reachable by reference and by
    // search, like any tool result.
    let note = format!("{} FACT_ALPHA is 42", "m".repeat(3000));
    let script = vec![
        calls(&note, &[("read_file", json!({"path":"a.txt"}))]),
        call("recall", json!({"ref":"note:0"})),
        call("recall", json!({"query":"fact_alpha"})),
        answer("42"),
    ];
    let (result, sent) = drive(
        script,
        vec![Message::text(Role::User, "remember")],
        &[("a.txt", "x\n")],
    );
    assert_eq!(result.unwrap(), "42");
    let page: Value = serde_json::from_str(&tool_results(&sent[2]).pop().unwrap()).unwrap();
    assert!(
        page["content"]
            .as_str()
            .unwrap()
            .ends_with("FACT_ALPHA is 42"),
        "{page}"
    );
    let found: Value = serde_json::from_str(&tool_results(&sent[3]).pop().unwrap()).unwrap();
    assert_eq!(found["matches"][0]["ref"], "note:0", "{found}");
}

#[test]
fn recall_returns_what_a_label_or_an_omission_left_behind() {
    // 401 lines of ~155 bytes: a 400-line read is far over the inline cap.
    let line = "y".repeat(150);
    let big: String = (1..=401)
        .map(|i| {
            if i == 350 {
                "MARKER_MIDDLE\n".to_owned()
            } else {
                format!("{line}{i}\n")
            }
        })
        .collect();
    let script = vec![
        call("read_file", json!({"path":"big.txt","line_count":400})),
        call("recall", json!({"query":"marker_middle"})),
        answer("found it"),
    ];
    let (result, sent) = drive(
        script,
        vec![Message::text(Role::User, "find the marker in big.txt")],
        &[("big.txt", &big)],
    );
    assert_eq!(result.unwrap(), "found it");
    let shown = &tool_results(&sent[1])[0];
    // The clipped result is still the tool's JSON, with its small fields intact.
    let page: Value = serde_json::from_str(shown).unwrap();
    assert_eq!(page["total_lines"], 401);
    let content = page["content"].as_str().unwrap();
    // The lines from the start that fit survive, and the next page starts after them.
    assert!(content.starts_with("1: yyy"), "{content}");
    let kept = content.lines().count();
    assert_eq!(page["next_page_arguments"]["start_line"], kept + 1);
    assert!(!shown.contains("MARKER_MIDDLE"));
    // What the page left out is still searched, and says where it is.
    let found: Value = serde_json::from_str(&tool_results(&sent[2]).pop().unwrap()).unwrap();
    assert_eq!(found["matches"][0]["ref"], "tool:0", "{found}");
    assert_eq!(found["matches"][0]["line"], "350: MARKER_MIDDLE", "{found}");
}

#[test]
fn rereading_the_same_result_points_to_search() {
    let script = vec![
        call("read_file", json!({"path":"a.txt"})),
        call("recall", json!({"ref":"tool:0"})),
        call("recall", json!({"ref":"tool:0","offset":0})),
        call("recall", json!({"ref":"tool:0","offset":3})),
        answer("done"),
    ];
    let (result, sent) = drive(
        script,
        vec![Message::text(Role::User, "read a.txt")],
        &[("a.txt", "alpha\n")],
    );
    assert_eq!(result.unwrap(), "done");
    let first: Value = serde_json::from_str(&tool_results(&sent[2]).pop().unwrap()).unwrap();
    assert!(first.get("hint").is_none(), "{first}");
    let second: Value = serde_json::from_str(&tool_results(&sent[3]).pop().unwrap()).unwrap();
    assert!(
        second["hint"].as_str().unwrap().contains("query"),
        "{second}"
    );
    // Reading on from another offset is paging, not rereading.
    let next: Value = serde_json::from_str(&tool_results(&sent[4]).pop().unwrap()).unwrap();
    assert!(next.get("hint").is_none(), "{next}");
}

#[test]
fn a_long_command_result_keeps_its_exit_code_and_the_end_of_each_stream() {
    let stderr: String = (0..3000)
        .map(|i| format!("   Compiling crate{i}\n"))
        .collect();
    let stderr = format!("{stderr}error[E0425]: cannot find value `x`\n");
    let stdout: String = (0..2000)
        .map(|i| format!("test case_{i} ... ok\n"))
        .collect();
    let stdout = format!("{stdout}test result: FAILED. 1999 passed; 1 failed\n");
    let output =
        json!({"exit_code":101,"stderr":stderr,"stdout":stdout,"timed_out":false}).to_string();
    let shown = inline(&output, "tool:7", INLINE_BYTES);
    assert!(
        shown.len() < INLINE_BYTES + INLINE_BYTES / 4,
        "{}",
        shown.len()
    );
    let shown: Value = serde_json::from_str(&shown).unwrap();
    assert_eq!(shown["exit_code"], 101);
    assert_eq!(shown["timed_out"], false);
    let stderr = shown["stderr"].as_str().unwrap();
    let stdout = shown["stdout"].as_str().unwrap();
    assert!(stderr.ends_with("cannot find value `x`\n"), "{stderr}");
    assert!(stdout.ends_with("1 failed\n"), "{stdout}");
    assert!(stdout.contains("recall {\"ref\":\"tool:7\"}"), "{stdout}");
}

#[test]
fn recall_searches_every_earlier_result_by_line_oldest_first() {
    // Facts spread over three files read in turn, one of them corrected later: a
    // single query must bring back every line about the project, with where it came
    // from, in reading order, so the last match is the latest value.
    let files = [
        (
            "a.txt",
            "Memo 1: project ALPHA has site Porto.\nMemo 2: project BETA has site Kochi.\n",
        ),
        ("b.txt", "Memo 3: nothing about it here.\n"),
        (
            "c.txt",
            "Memo 4: Correction: the site of project Alpha is now Quito.\n",
        ),
    ];
    let script = vec![
        call("read_file", json!({"path":"a.txt"})),
        call("read_file", json!({"path":"b.txt"})),
        call("read_file", json!({"path":"c.txt"})),
        call("recall", json!({"query":"project alpha"})),
        call("recall", json!({"query":"project alpha","offset":1})),
        answer("Quito"),
    ];
    let (result, sent) = drive(
        script,
        vec![Message::text(Role::User, "where is ALPHA?")],
        &files,
    );
    assert_eq!(result.unwrap(), "Quito");
    let found: Value = serde_json::from_str(tool_results(&sent[4]).last().unwrap()).unwrap();
    assert_eq!(found["total_matches"], 2, "{found}");
    let matches = found["matches"].as_array().unwrap();
    assert_eq!(matches[0]["ref"], "tool:0");
    assert!(
        matches[0]["line"].as_str().unwrap().contains("site Porto"),
        "{found}"
    );
    assert_eq!(matches[1]["ref"], "tool:2");
    assert!(
        matches[1]["line"].as_str().unwrap().contains("now Quito"),
        "{found}"
    );
    // A JSON result is searched by its own lines, not as one escaped string.
    assert!(
        !matches[0]["line"].as_str().unwrap().contains("BETA"),
        "{found}"
    );
    // Paging resumes after the first match, and earlier recall pages are not searched
    // again, or every query would find its own previous answers.
    let paged: Value = serde_json::from_str(tool_results(&sent[5]).last().unwrap()).unwrap();
    assert_eq!(paged["total_matches"], 2, "{paged}");
    assert_eq!(paged["matches"].as_array().unwrap().len(), 1, "{paged}");
    assert_eq!(paged["matches"][0]["ref"], "tool:2");
}

#[test]
fn the_latest_requests_arrive_in_full_and_older_ones_as_an_index() {
    let transcript = vec![
        Message::text(Role::User, "OLDEST_REQUEST rename foo to bar"),
        Message::text(Role::Assistant, "OLDEST_REPLY renamed it"),
        Message::text(Role::User, "MIDDLE_REQUEST list the tests"),
        Message::text(Role::Assistant, "MIDDLE_REPLY there are three"),
        Message::text(Role::User, "LATEST_REQUEST suggest two fixes"),
        Message::text(Role::Assistant, "LATEST_REPLY first, second"),
        Message::text(Role::User, "CURRENT_REQUEST expand the second one"),
    ];
    let script = vec![call("recall", json!({"ref":"request:0"})), answer("ok")];
    let (result, sent) = drive(script, transcript, &[]);
    assert_eq!(result.unwrap(), "ok");
    let first = sent[0].to_string();
    assert!(first.contains("CURRENT_REQUEST expand the second one"));
    // The last two requests arrive with their replies, so a follow-up such as
    // "expand the second one" needs no recall.
    for text in [
        "MIDDLE_REQUEST",
        "MIDDLE_REPLY",
        "LATEST_REQUEST",
        "LATEST_REPLY",
    ] {
        assert!(first.contains(text), "{text}: {first}");
    }
    // The oldest is an index line, and its reply body is not sent.
    assert!(first.contains("[request:0] OLDEST_REQUEST"), "{first}");
    assert!(!first.contains("OLDEST_REPLY"), "{first}");
    // It is still reachable: recalling it returns the request and its reply.
    assert!(sent[1].to_string().contains("OLDEST_REPLY"));
}

#[test]
fn no_earlier_request_is_dropped_however_long_the_conversation() {
    // Forty long earlier requests overflow the index budget: the first ones, where a
    // conversation's rules are usually given, and the newest are listed, the ones
    // between summarized in one line, and every one is still found by search and by
    // reference.
    let filler = "x".repeat(1100);
    let mut transcript = Vec::new();
    for i in 0..40 {
        let text = if i == 0 {
            format!("RULE_SENTINEL: every new error code goes in ORD-7xxx. {filler}")
        } else {
            format!("routine request {i} {filler}")
        };
        transcript.push(Message::text(Role::User, text));
        transcript.push(Message::text(Role::Assistant, format!("done {i}")));
    }
    transcript.push(Message::text(
        Role::User,
        "CURRENT_REQUEST what rules did we agree on?",
    ));
    let script = vec![
        call("recall", json!({"query":"rule_sentinel"})),
        call("recall", json!({"ref":"request:0"})),
        answer("ORD-7xxx"),
    ];
    let (result, sent) = drive(script, transcript, &[]);
    assert_eq!(result.unwrap(), "ORD-7xxx");
    let first = sent[0].to_string();
    // The index is bounded: the middle is summarized in one line, not listed.
    assert!(first.contains("requests, not listed"), "{first}");
    assert!(first.contains("[request:0] RULE_SENTINEL"), "{first}");
    assert!(first.contains("routine request 37"), "{first}");
    let listed = (0..38)
        .filter(|i| first.contains(&format!("[request:{i}] ")))
        .count();
    assert!((5..38).contains(&listed), "{listed}");
    assert!(first.len() < 80_000, "{}", first.len());
    let found: Value = serde_json::from_str(&tool_results(&sent[1]).pop().unwrap()).unwrap();
    assert_eq!(found["total_matches"], 1, "{found}");
    assert_eq!(found["matches"][0]["ref"], "request:0", "{found}");
    assert!(
        tool_results(&sent[2])
            .pop()
            .unwrap()
            .contains("RULE_SENTINEL")
    );
}

#[test]
fn a_rule_given_long_ago_is_listed_in_full() {
    // The rule's key part sits past the first 120 characters, as in a measured session
    // that forgot "Since 3.5:" because its index line was cut there.
    let rule = "New team rule starting today, please remember it: every new public function you \
                add must have a docstring that starts with \"Since 3.5:\". Just acknowledge.";
    let mut transcript = vec![
        Message::text(Role::User, rule),
        Message::text(Role::Assistant, "Acknowledged."),
    ];
    for i in 0..40 {
        transcript.push(Message::text(Role::User, format!("routine request {i}")));
        transcript.push(Message::text(Role::Assistant, "ok"));
    }
    transcript.push(Message::text(Role::User, "add a function"));
    let (result, sent) = drive(vec![answer("ok")], transcript, &[]);
    assert_eq!(result.unwrap(), "ok");
    let first = sent[0].to_string();
    assert!(
        first.contains(r#"starts with \"Since 3.5:\". Just acknowledge."#),
        "{first}"
    );
    assert!(
        first.contains("still hold unless a later request replaced them"),
        "{first}"
    );
}

#[test]
fn a_repeated_request_is_listed_once() {
    let mut transcript = Vec::new();
    for i in 0..6 {
        transcript.push(Message::text(Role::User, "Next support ticket: triage it."));
        transcript.push(Message::text(
            Role::Assistant,
            format!("Severity: S{}", i % 4 + 1),
        ));
    }
    transcript.push(Message::text(Role::User, "now"));
    let (result, sent) = drive(vec![answer("ok")], transcript, &[]);
    assert_eq!(result.unwrap(), "ok");
    let first = sent[0].to_string();
    assert!(
        first.contains("[request:0] Next support ticket: triage it."),
        "{first}"
    );
    assert!(
        first.contains("[request:3] same request as request:0"),
        "{first}"
    );
    assert_eq!(
        first.matches("Next support ticket: triage it.").count(),
        3,
        "{first}"
    );
}

#[test]
fn tool_results_of_earlier_requests_stay_reachable() {
    use crate::domain::transcript::{RecordedCall, RecordedTurn, Replay};
    // A ticket read through a tool forty requests ago: the reply never named the
    // customer, only the tool result did. Search and a nested reference reach it.
    let with_tool = |reply: &str, output: &str| Message {
        replay: Some(Replay {
            turn: RecordedTurn {
                origin: None,
                text: String::new(),
                calls: vec![RecordedCall {
                    index: 0,
                    id: "tool:1:0".into(),
                    name: "run".into(),
                    arguments: r#"{"command":"python3 tools/ticket.py next"}"#.into(),
                }],
                output: Vec::new(),
                reasoning: None,
            },
            results: vec![output.into()],
        }),
        ..Message::text(Role::Assistant, reply)
    };
    let mut transcript = vec![
        Message::text(Role::User, "next ticket"),
        with_tool(
            "Severity: S2",
            r#"{"stdout":"Ticket T-1055 | opened by Kofi Halvorsen\nAmount 226.52"}"#,
        ),
    ];
    for i in 1..40 {
        transcript.push(Message::text(Role::User, format!("routine request {i}")));
        transcript.push(Message::text(Role::Assistant, format!("done {i}")));
    }
    transcript.push(Message::text(Role::User, "Who opened T-1055?"));
    let script = vec![
        call("recall", json!({"query":"t-1055"})),
        call("recall", json!({"ref":"request:0/tool:0"})),
        call("recall", json!({"ref":"request:0"})),
        answer("Kofi Halvorsen"),
    ];
    let (result, sent) = drive(script, transcript, &[]);
    assert_eq!(result.unwrap(), "Kofi Halvorsen");
    // Nothing of the old tool result is inline; the frame stays bounded.
    assert!(!sent[0].to_string().contains("Kofi"), "{}", sent[0]);
    let found: Value = serde_json::from_str(&tool_results(&sent[1]).pop().unwrap()).unwrap();
    assert_eq!(found["matches"][0]["ref"], "request:0/tool:0", "{found}");
    assert!(
        found["matches"][0]["line"]
            .as_str()
            .unwrap()
            .contains("Kofi Halvorsen"),
        "{found}"
    );
    let full = tool_results(&sent[2]).pop().unwrap();
    assert!(full.contains("Amount 226.52"), "{full}");
    let listing = tool_results(&sent[3]).pop().unwrap();
    assert!(listing.contains("request:0/tool:0"), "{listing}");
}

#[test]
fn the_index_counts_the_tool_results_behind_an_earlier_reply() {
    use crate::domain::transcript::{RecordedCall, RecordedTurn, Replay};
    let reply = Message {
        replay: Some(Replay {
            turn: RecordedTurn {
                origin: None,
                text: String::new(),
                calls: vec![RecordedCall {
                    index: 0,
                    id: "t".into(),
                    name: "run".into(),
                    arguments: "{}".into(),
                }],
                output: Vec::new(),
                reasoning: None,
            },
            results: vec!["out".into()],
        }),
        ..Message::text(Role::Assistant, "done")
    };
    let mut transcript = vec![Message::text(Role::User, "OLD_ONE"), reply];
    for i in 0..3 {
        transcript.push(Message::text(Role::User, format!("later {i}")));
        transcript.push(Message::text(Role::Assistant, "ok"));
    }
    transcript.push(Message::text(Role::User, "now"));
    let (result, sent) = drive(vec![answer("ok")], transcript, &[]);
    assert_eq!(result.unwrap(), "ok");
    assert!(
        sent[0]
            .to_string()
            .contains("[request:0] OLD_ONE (replied 4 chars, 1 tool results)"),
        "{}",
        sent[0]
    );
}

#[test]
fn a_round_replays_what_the_model_said_and_its_reasoning_with_its_calls() {
    let turn = json!({"choices":[{"message":{"content":"PLAN_TEXT read a.txt first",
        "reasoning_content":"REASONING_TEXT",
        "tool_calls":[{"id":"c-1","type":"function",
            "function":{"name":"read_file","arguments":"{\"path\":\"a.txt\"}"}}]},
        "finish_reason":"tool_calls"}]})
    .to_string();
    let (result, sent) = drive_model(
        "deepseek-fixture",
        vec![turn, answer("done")],
        vec![Message::text(Role::User, "read a.txt")],
        &[("a.txt", "alpha")],
    );
    assert_eq!(result.unwrap(), "done");
    let replayed = messages_of(&sent[1])
        .into_iter()
        .find(|m| m["role"] == "assistant" && m.get("tool_calls").is_some())
        .unwrap();
    assert_eq!(
        replayed["content"], "PLAN_TEXT read a.txt first",
        "{replayed}"
    );
    assert_eq!(
        replayed["reasoning_content"], "REASONING_TEXT",
        "{replayed}"
    );
}

#[test]
fn the_same_tool_call_can_run_again_in_one_request() {
    // Edit, run the same check, edit again, run the same check again: the ordinary
    // fix-and-retest cycle. A repeated identical call must not be refused.
    let script = vec![
        call("write_file", json!({"path":"a.txt","content":"one"})),
        call("read_file", json!({"path":"a.txt"})),
        call("write_file", json!({"path":"a.txt","content":"two"})),
        call("read_file", json!({"path":"a.txt"})),
        answer("two"),
    ];
    let (result, sent) = drive(
        script,
        vec![Message::text(Role::User, "write a.txt twice")],
        &[],
    );
    assert_eq!(result.unwrap(), "two");
    let last = sent[4].to_string();
    assert!(!last.contains("repeated effect"), "{last}");
    assert!(last.contains("two"), "{last}");
}

#[test]
fn the_last_round_asks_for_a_wrap_up_and_its_reply_is_delivered() {
    let mut script: Vec<String> = (0..MAX_ROUNDS - 1)
        .map(|i| call("list_directory", json!({"path":".","n":i})))
        .collect();
    script.push(answer("SUMMARY done three of four steps"));
    let (result, sent) = drive(script, vec![Message::text(Role::User, "long task")], &[]);
    assert_eq!(sent.len(), MAX_ROUNDS);
    assert_eq!(result.unwrap(), "SUMMARY done three of four steps");
    let last = messages_of(&sent[MAX_ROUNDS - 1]);
    assert_eq!(last.last().unwrap()["content"], WRAP_UP);
    // The round before it may still call tools, and is told to save its results now.
    let before = messages_of(&sent[MAX_ROUNDS - 2]);
    assert_eq!(before.last().unwrap()["content"], SAVE_NOW);
    assert!(!sent[MAX_ROUNDS - 2].to_string().contains(WRAP_UP));
    assert!(!sent[MAX_ROUNDS - 3].to_string().contains(SAVE_NOW));
}

#[test]
fn the_round_limit_is_reported_when_the_wrap_up_still_calls_tools() {
    let script: Vec<String> = (0..MAX_ROUNDS)
        .map(|i| call("list_directory", json!({"path":".","n":i})))
        .collect();
    let (result, sent) = drive(script, vec![Message::text(Role::User, "loop forever")], &[]);
    assert_eq!(sent.len(), MAX_ROUNDS);
    assert!(result.unwrap_err().contains("上限"));
}

#[path = "agent_loop_reliability_tests.rs"]
mod reliability;

/// Runs `script` in a workspace holding a small picture, for a model that takes images
/// or is not known to.
fn drive_with_picture(takes_images: bool, script: Vec<String>) -> Vec<Value> {
    let root = tempfile::tempdir().unwrap();
    let picture = image::RgbImage::from_pixel(8, 6, image::Rgb([0, 0, 255]));
    picture.save(root.path().join("chart.png")).unwrap();
    let workspace = crate::workspace::Workspace::open(root.path()).unwrap();
    let tools = SessionTools::new(workspace.clone());
    let (mut settings, server) = scripted_service(
        script
            .iter()
            .map(|b| ("200 OK", "application/json", b.as_str()))
            .collect(),
    );
    set_protocol(&mut settings, inference::Api::Chat);
    settings.model = "fixture".into();
    let mut context = crate::domain::model::ModelContext::new(
        128_000,
        None,
        crate::domain::model::ContextSource::ModelsDev,
    )
    .unwrap();
    context.images = Some(takes_images);
    settings.model_contexts.insert("fixture".into(), context);
    let transcript = vec![Message::text(Role::User, "What colour is chart.png?")];
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime
        .block_on(async {
            tools.prepare().await?;
            let prepared = crate::agent::context::prepare_messages(
                &settings,
                &transcript,
                Some(&workspace),
                Some(&tools),
            )?;
            let mut reporter = Reporter::new(|_| {});
            run(
                &settings,
                &prepared,
                &transcript,
                &tools,
                None,
                &mut reporter,
                &mut |_| {},
            )
            .await
        })
        .unwrap();
    bodies(&server.join().unwrap())
}

fn offers(body: &Value, tool: &str) -> bool {
    body["tools"]
        .as_array()
        .is_some_and(|tools| tools.iter().any(|t| t["function"]["name"] == tool))
}

#[test]
fn a_viewed_image_reaches_the_model_after_its_round() {
    let bodies = drive_with_picture(
        true,
        vec![
            call("view_image", json!({"path":"chart.png"})),
            answer("It is blue."),
        ],
    );
    assert!(offers(&bodies[0], "view_image"));
    let messages = messages_of(&bodies[1]);
    let tool = messages.iter().position(|m| m["role"] == "tool").unwrap();
    assert!(
        messages[tool]["content"]
            .as_str()
            .unwrap()
            .contains("\"width\":8")
    );
    let follow = &messages[tool + 1];
    assert_eq!(follow["role"], "user");
    let parts = follow["content"].as_array().expect("text and the picture");
    assert_eq!(
        parts[0]["text"],
        "The images you asked to view, in order: [tool:0] chart.png"
    );
    let url = parts[1]["image_url"]["url"].as_str().unwrap();
    assert!(url.starts_with("data:image/png;base64,"), "{url}");
}

#[test]
fn models_not_known_to_take_images_are_not_offered_the_image_tool() {
    let bodies = drive_with_picture(false, vec![answer("I cannot look at it.")]);
    assert!(!offers(&bodies[0], "view_image"));
    assert!(offers(&bodies[0], "read_file"));
}

#[test]
fn only_the_latest_images_are_sent_again() {
    let mut script: Vec<String> = (0..6)
        .map(|n| {
            call(
                "view_image",
                json!({"path": format!("{}chart.png", "./".repeat(n))}),
            )
        })
        .collect();
    script.push(answer("Seen them all."));
    let bodies = drive_with_picture(true, script);
    let pictures = |body: &Value| {
        messages_of(body)
            .iter()
            .filter(|m| m["role"] == "user" && m["content"].is_array())
            .filter(|m| {
                m["content"][0]["text"]
                    .as_str()
                    .is_some_and(|t| t.starts_with("The images you asked to view"))
            })
            .map(|m| m["content"][0]["text"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(pictures(&bodies[1]).len(), 1);
    let last = pictures(bodies.last().unwrap());
    assert_eq!(last.len(), MAX_IMAGES);
    assert!(last[0].ends_with("[tool:2] ././chart.png"), "{last:?}");
    assert!(last[3].contains("[tool:5] ./././././chart.png"), "{last:?}");
    assert!(last[3].contains("2 viewed earlier in this request are not"));
    assert!(!last[2].contains("viewed earlier"));
}

#[test]
fn the_latest_images_are_kept_within_a_round_too() {
    let viewed = |paths: std::ops::Range<usize>| -> Vec<(&str, Value)> {
        paths
            .map(|n| {
                (
                    "view_image",
                    json!({"path": format!("{}chart.png", "./".repeat(n))}),
                )
            })
            .collect()
    };
    let script = vec![
        calls("Three first.", &viewed(0..3)),
        calls("Two more.", &viewed(3..5)),
        answer("Seen them."),
    ];
    let bodies = drive_with_picture(true, script);
    let last = messages_of(bodies.last().unwrap())
        .iter()
        .filter_map(|m| m["content"][0]["text"].as_str())
        .filter(|text| text.starts_with("The images you asked to view"))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    assert_eq!(last.len(), 2, "{last:?}");
    assert!(
        last[0].ends_with("[tool:1] ./chart.png, [tool:2] ././chart.png"),
        "{last:?}"
    );
    assert!(last[1].contains("[tool:3] ./././chart.png, [tool:4] ././././chart.png"));
    assert!(last[1].contains("1 viewed earlier"));
}

#[test]
fn pages_fetched_in_one_round_are_read_at_the_same_time() {
    // A local site that takes a while to answer each page.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                use std::io::{BufRead, Write};
                let mut stream = stream;
                let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let path = line.split(' ').nth(1).unwrap_or("/").to_owned();
                while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                    line.clear();
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
                let body = format!("PAGE{path}");
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });
    let fetches: Vec<(&str, Value)> = (0..6)
        .map(|i| {
            (
                "fetch_url",
                json!({"url":format!("http://127.0.0.1:{port}/p{i}")}),
            )
        })
        .collect();
    let started = std::time::Instant::now();
    let (result, sent) = drive(
        vec![calls("", &fetches), answer("done")],
        vec![Message::text(Role::User, "read them")],
        &[],
    );
    let elapsed = started.elapsed();
    assert_eq!(result.unwrap(), "done");
    let results = tool_results(&sent[1]);
    assert_eq!(results.len(), 6);
    // In the order they were asked for.
    for (i, result) in results.iter().enumerate() {
        assert!(result.contains(&format!("PAGE/p{i}")), "{result}");
    }
    // Four at a time, then the other two: two waits rather than six.
    assert!(
        elapsed >= std::time::Duration::from_millis(1000)
            && elapsed < std::time::Duration::from_millis(2500),
        "{elapsed:?}"
    );
}

#[test]
fn a_frame_that_does_not_fit_folds_step_by_step_and_keeps_notes_while_it_can() {
    let mut rounds: Vec<Round> = (0..9)
        .map(|i| Round::new(i, None, format!("note {i}"), None, Vec::new(), Vec::new()))
        .collect();
    let mut folding = Folding::default();
    let mut steps = Vec::new();
    while make_room(&mut rounds, &mut folding) {
        steps.push((folding.folded, folding.terse));
    }
    // Every earlier round to its labels and notes first, none terse yet; then the
    // oldest notes go a few at a time.
    assert_eq!(steps[0], (8, 0));
    assert_eq!(steps[1], (8, 2));
    assert_eq!(steps.last(), Some(&(8, 8)));
    assert!(steps.windows(2).all(|pair| pair[0].1 < pair[1].1));
}

#[test]
fn refitting_clips_only_after_folding_and_keeps_the_original_for_recall() {
    let output = "长日志😀".repeat(1000);
    let call = ToolCall {
        index: 0,
        id: "c".into(),
        name: "run_command".into(),
        arguments: "{}".into(),
    };
    let latest = Exchange::new(0, call, output.clone(), INLINE_BYTES);
    let mut rounds = [
        Round::new(0, None, "earlier".into(), None, vec![], vec![]),
        Round::new(1, None, String::new(), None, vec![], vec![latest]),
    ];
    let mut folding = Folding::default();
    for terse in 0..=1 {
        assert!(make_room(&mut rounds, &mut folding));
        assert_eq!((folding.folded, folding.terse), (1, terse));
        assert_eq!(rounds[1].exchanges[0].shown, output);
    }
    let mut size = weight(&output);
    while make_room(&mut rounds, &mut folding) {
        let exchange = &rounds[1].exchanges[0];
        assert!(weight(&exchange.shown) < size);
        size = weight(&exchange.shown);
        assert_eq!(exchange.output, output);
        assert_eq!(rounds[1].inline_tokens, rounds[1].measure_inline());
    }
    assert!(size < MIN_CLIP_BYTES * 2);
}

#[test]
fn calls_a_failed_model_call_announced_are_closed_as_not_run() {
    use crate::domain::execution::{Step, StepStatus};
    use crate::inference::TurnProgress;
    let mut steps: Vec<Step> = Vec::new();
    let mut reporter = Reporter::new(|step| step.record(&mut steps));
    reporter.model_started(1);
    reporter.progress(TurnProgress::ToolPreparing(ToolCall {
        index: 0,
        id: "c".into(),
        name: "read_file".into(),
        arguments: r#"{"path":"a.txt"}"#.into(),
    }));
    reporter.model_finished(Err("the request is too large"));
    drop(reporter);
    // Left running, the end of the request would mark it stopped by the user.
    let latest = |prefix: &str| {
        steps
            .iter()
            .rfind(|step| step.id.starts_with(prefix))
            .unwrap()
            .status
    };
    assert_eq!(latest("tool:"), StepStatus::Failed);
    assert_eq!(latest("model:"), StepStatus::Failed);
}

#[test]
fn calls_past_the_round_limit_are_recorded_as_not_run() {
    use crate::domain::execution::{Step, StepStatus};
    use crate::inference::TurnProgress;
    let mut steps: Vec<Step> = Vec::new();
    let mut reporter = Reporter::new(|step| step.record(&mut steps));
    reporter.model_started(1);
    let asked = ToolCall {
        index: 0,
        id: "c".into(),
        name: "read_file".into(),
        arguments: r#"{"path":"a.txt"}"#.into(),
    };
    reporter.progress(TurnProgress::ToolPreparing(asked.clone()));
    let turn = crate::inference::Turn {
        calls: vec![asked],
        ..Default::default()
    };
    reporter.model_finished(Ok(&turn));
    reporter.calls_past_the_limit();
    drop(reporter);
    // A later request tells the model the call did not run, not that it may have been
    // cut off after doing something.
    let tool = steps
        .iter()
        .rfind(|step| step.id.starts_with("tool:"))
        .unwrap();
    assert_eq!(tool.status, StepStatus::Failed);
    assert!(tool.result_confirmed);
    assert!(tool.output.contains("not_run"), "{}", tool.output);
}

#[test]
fn a_quiet_process_polled_round_after_round_is_not_called_a_repeat() {
    let poll = ToolCall {
        index: 0,
        id: "c".into(),
        name: "read_process_output".into(),
        arguments: r#"{"session_id":"term-1","cursor":12,"wait_ms":10000}"#.into(),
    };
    let snapshot = |status: &str| {
        json!({"session_id":"term-1","status":status,"stdout":"","cursor":12}).to_string()
    };
    let rounds = |output: &str| -> Vec<Round> {
        (0..2)
            .map(|index| {
                let exchange = Exchange::new(index, poll.clone(), output.into(), 4096);
                Round::new(index, None, String::new(), None, Vec::new(), vec![exchange])
            })
            .collect()
    };
    // A build still running says nothing for a while; the next poll may well change.
    let running = snapshot("running");
    assert_eq!(
        repeat_note(&rounds(&running), &poll, running.clone()),
        running
    );
    // One that has exited says the same for good.
    let exited = snapshot("exited");
    assert!(repeat_note(&rounds(&exited), &poll, exited.clone()).contains("will not change"));
}

#[test]
fn a_call_repeated_with_the_same_result_round_after_round_is_pointed_out() {
    let same = || call("read_file", json!({"path":"a.txt"}));
    let script = vec![same(), same(), same(), same(), answer("done")];
    let (result, sent) = drive(
        script,
        vec![Message::text(Role::User, "read a.txt")],
        &[("a.txt", "alpha\n")],
    );
    assert_eq!(result.unwrap(), "done");
    let latest = |n: usize| tool_results(&sent[n]).pop().unwrap();
    // The first two reads are plain; from the third the model is told.
    assert!(!latest(1).contains("repeated") && !latest(2).contains("repeated"));
    for n in [3, 4] {
        let result: Value = serde_json::from_str(&latest(n)).unwrap();
        assert!(
            result["repeated"]
                .as_str()
                .unwrap()
                .contains("will not change"),
            "{result}"
        );
        assert!(result["content"].as_str().unwrap().contains("alpha"));
    }
}

/// A folded call says what it was about: the page, the query, the file it moved or
/// patched, not only its name.
#[test]
fn folded_calls_name_their_page_query_or_file() {
    let labelled = |name: &str, arguments: Value| {
        let call = ToolCall {
            index: 0,
            id: "c".into(),
            name: name.into(),
            arguments: arguments.to_string(),
        };
        label(5, &call, "{}")
    };
    for (name, arguments, subject) in [
        (
            "fetch_url",
            json!({"url": "https://docs.rs/serde"}),
            "https://docs.rs/serde",
        ),
        (
            "web_search",
            json!({"query": "tokio select"}),
            "tokio select",
        ),
        (
            "move_path",
            json!({"source": "a.rs", "destination": "b.rs"}),
            "a.rs",
        ),
        (
            "apply_patch",
            json!({"edits": [{"path": "src/lib.rs", "old_text": "a", "new_text": "b"}]}),
            "src/lib.rs",
        ),
    ] {
        let shown = labelled(name, arguments);
        assert!(shown.contains(&format!("{name} {subject}")), "{shown}");
    }
}

/// A file sent with a request that did not finish is not sent again with the request
/// that continues it, but its text stays one `recall` or search away.
#[test]
fn the_files_of_an_earlier_request_stay_within_recall() {
    // Kept on disk, as a chat keeps them, and read only when needed.
    let folder = crate::workspace::fixture();
    let kept = folder.join("spec-file");
    std::fs::write(&kept, "The server listens on 8123").unwrap();
    let mut first = Message::text(Role::User, "implement the spec\n\n[Sent files: spec.txt]");
    first.attachments.push(Attachment {
        id: "spec".into(),
        name: "spec.txt".into(),
        media_type: "text/plain".into(),
        byte_len: 26,
        path: Some(std::sync::Arc::new(kept)),
        data: None,
    });
    let transcript = vec![
        first,
        Message::text(
            Role::Assistant,
            "[This request ended with an error before a reply.]",
        ),
        Message::text(Role::User, "continue"),
    ];
    let (result, sent) = drive(
        vec![
            call("recall", json!({"query": "listens on"})),
            answer("port 8123"),
        ],
        transcript,
        &[],
    );
    assert_eq!(result.unwrap(), "port 8123");
    let first_request = sent[0].to_string();
    assert!(
        first_request.contains("The text of spec.txt: recall request:0/tool:0"),
        "{first_request}"
    );
    // Named, not sent again.
    assert!(!first_request.contains("listens on"), "{first_request}");
    let found: Value = serde_json::from_str(&tool_results(&sent[1]).pop().unwrap()).unwrap();
    assert_eq!(found["matches"][0]["ref"], "request:0/tool:0", "{found}");
    let _ = std::fs::remove_dir_all(folder);
}

/// Requests that only say to go on leave the task they go on with in full, its lists
/// and code intact, however many of them there are.
#[test]
fn a_task_continued_again_and_again_stays_in_full() {
    let steps: String = (1..=60)
        .map(|i| format!("- step {i}: implement handler_{i} in `src/h{i}.rs`\n"))
        .collect();
    let task = format!("Build the API:\n{steps}```toml\n[server]\nport = 8123\n```\n");
    assert!(task.chars().count() > 1200);
    let mut transcript = vec![
        Message::text(Role::User, task.clone()),
        Message::text(
            Role::Assistant,
            "[This request ended with an error before a reply.]",
        ),
    ];
    for _ in 0..3 {
        transcript.push(Message::text(Role::User, "Continue"));
        transcript.push(Message::text(Role::Assistant, "Did a few more."));
    }
    transcript.push(Message::text(Role::User, "Continue"));
    let (result, sent) = drive(vec![answer("ok")], transcript, &[]);
    assert_eq!(result.unwrap(), "ok");
    let first = sent[0].to_string();
    for kept in [
        "- step 60: implement handler_60",
        "port = 8123",
        "request:0, in full",
    ] {
        assert!(first.contains(kept), "{kept}: {first}");
    }
    // A request with a task of its own needs nothing more.
    let (_, sent) = drive(
        vec![answer("ok")],
        vec![
            Message::text(Role::User, task),
            Message::text(Role::Assistant, "done"),
            Message::text(Role::User, "Continue"),
            Message::text(Role::Assistant, "done"),
            Message::text(Role::User, "Continue"),
            Message::text(Role::Assistant, "done"),
            Message::text(Role::User, "Now write the README for the new handlers"),
        ],
        &[],
    );
    assert!(!sent[0].to_string().contains("in full:"));
}

/// Arguments still not JSON when asked for again end no request: that call says what
/// went wrong, the others in its round run, and the model goes on.
#[test]
fn a_call_garbled_twice_is_told_so_and_the_request_goes_on() {
    let garbled = json!({"choices":[{"message":{"content":"","tool_calls":[
        {"id":"c1","type":"function","function":{"name":"write_file","arguments":"{\"path\": \"a.py\", \"content\": \"print(\"hi\")\"}"}},
        {"id":"c2","type":"function","function":{"name":"read_file","arguments":json!({"path":"b.txt"}).to_string()}}
    ]},"finish_reason":"tool_calls"}]})
    .to_string();
    let (result, sent) = drive(
        vec![garbled.clone(), garbled, answer("rewrote it")],
        vec![Message::text(Role::User, "write a.py")],
        &[("b.txt", "kept\n")],
    );
    assert_eq!(result.unwrap(), "rewrote it");
    let results = tool_results(&sent[2]);
    assert!(
        results[0].contains("\"error\"") && results[0].contains("JSON"),
        "{results:?}"
    );
    assert!(results[1].contains("kept"), "{results:?}");
}

#[test]
fn a_call_cut_off_by_the_output_limit_is_told_to_write_in_parts_without_asking_again() {
    let cut = json!({"choices":[{"message":{"content":"Writing it now.","tool_calls":[
        {"id":"c1","type":"function","function":{"name":"read_file","arguments":json!({"path":"b.txt"}).to_string()}},
        {"id":"c2","type":"function","function":{"name":"write_file","arguments":"{\"path\": \"big.py\", \"content\": \"def one():\\n    return 1\\n"}}
    ]},"finish_reason":"length"}]})
    .to_string();
    let (result, sent) = drive(
        vec![cut, answer("wrote it in parts")],
        vec![Message::text(Role::User, "write big.py")],
        &[("b.txt", "kept\n")],
    );
    assert_eq!(result.unwrap(), "wrote it in parts");
    // Not asked for again: the second request already carries the results.
    assert_eq!(sent.len(), 2);
    let results = tool_results(&sent[1]);
    assert!(results[0].contains("kept"), "{results:?}");
    assert!(
        results[1].contains("append")
            && (results[1].contains("输出上限") || results[1].contains("output limit")),
        "{results:?}"
    );
}

#[test]
fn a_round_is_recorded_with_the_names_its_calls_meant() {
    // Later requests replay the recorded rounds: a name the model wrote around a tool's
    // own is kept as the tool's, as the call ran.
    let script = vec![
        call("functions.ReadFile", json!({"path":"a.txt"})),
        call("functions.Recall", json!({"ref":"tool:0"})),
        answer("ok"),
    ];
    let (result, _, steps) = drive_recorded(
        "fixture",
        script,
        vec![Message::text(Role::User, "read")],
        &[("a.txt", "x\n")],
    );
    assert_eq!(result.unwrap(), "ok");
    let recorded = |id: &str| {
        let step = steps.iter().rfind(|step| step.id == id).unwrap();
        let turn = step.turn.as_ref().unwrap();
        turn.calls
            .iter()
            .map(|call| call.name.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(recorded("model:1"), ["read_file"]);
    assert_eq!(recorded("model:2"), ["recall"]);
}
