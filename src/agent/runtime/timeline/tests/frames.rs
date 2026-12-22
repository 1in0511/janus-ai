//! What the frames of a conversation show, and what they have in common.
use super::*;

/// The chat a run leaves behind: its request, its rounds and its reply, then `next`.
fn then(chat: &[Message], rounds: &[Message], reply: &str, next: &str) -> Vec<Message> {
    let mut chat = chat.to_vec();
    chat.extend_from_slice(rounds);
    chat.push(assistant(reply));
    chat.push(user(next));
    chat
}

fn reads(files: std::ops::Range<usize>, bytes: usize) -> Vec<Message> {
    files
        .map(|i| {
            recorded(
                &format!("NOTE_{i}"),
                &[read(&format!("src/f{i}.rs"), bytes)],
            )
        })
        .collect()
}

#[test]
fn every_frame_adds_to_the_last_one_across_requests() {
    let chat = [user(
        "look at the sources of this project and tell me what they do",
    )];
    let rounds = reads(0..5, 2_000);
    let mut first = opened(&chat, 160_000, None);
    let sent = worked(&mut first, &rounds, CLAUDE);
    for pair in sent.windows(2) {
        assert_eq!(shared(&pair[0], &pair[1]), pair[0].len());
    }
    let chat = then(
        &chat,
        &rounds,
        "They read files.",
        "what does f3.rs do in detail?",
    );
    let mut second = opened(&chat, 160_000, Some(first.remember()));
    let more = reads(5..8, 2_000);
    let later = worked(&mut second, &more, CLAUDE);
    let last = sent.last().unwrap();
    assert_eq!(shared(last, &later[0]), last.len(), "{:#?}", later[0]);
    // What follows is only the reply and the new request.
    assert_eq!(later[0].len(), last.len() + 2);
    assert!(later[0][last.len()].contains("They read files."));
    for pair in later.windows(2) {
        assert_eq!(shared(&pair[0], &pair[1]), pair[0].len());
    }
    // Numbers go on through the conversation.
    let (_, calls) = second.next();
    assert_eq!(calls, 8);
}

#[test]
fn a_conversation_changed_before_the_cut_starts_over() {
    let chat = [user(
        "look at the sources of this project and tell me what they do",
    )];
    let rounds = reads(0..3, 200);
    let mut first = opened(&chat, 160_000, None);
    let sent = worked(&mut first, &rounds, CLAUDE);
    let memory = || Some(opened_again(&chat, &rounds));
    fn opened_again(chat: &[Message], rounds: &[Message]) -> Memory {
        let mut timeline = opened(chat, 160_000, None);
        worked(&mut timeline, rounds, CLAUDE);
        timeline.remember()
    }
    // The request was edited: what the service holds is of no use any more.
    let mut edited = then(&chat, &rounds, "Done.", "go on");
    edited[0].content = "something else entirely, about the documentation of the project".into();
    let mut timeline = opened(&edited, 160_000, memory());
    let frames = worked(&mut timeline, &[], CLAUDE);
    assert!(shared(sent.last().unwrap(), &frames[0]) < 2);
    assert!(frames[0].concat().contains("something else entirely"));
    assert!(!frames[0].concat().contains("tell me what they do"));
    // The reply was taken back and asked for again: its rounds are gone.
    let again = [chat[0].clone()];
    let mut timeline = opened(&again, 160_000, memory());
    let frames = worked(&mut timeline, &[], CLAUDE);
    assert_eq!(frames[0].len(), 2);
    assert!(!frames[0].concat().contains("NOTE_0"));
}

#[test]
fn rounds_the_last_frame_never_saw_are_added_to_it() {
    // Stopped while its third round ran: the chat recorded it, the frames did not.
    let chat = [user(
        "look at the sources of this project and tell me what they do",
    )];
    let mut first = opened(&chat, 160_000, None);
    let rounds = reads(0..3, 200);
    let sent = worked(&mut first, &rounds[..2], CLAUDE);
    let chat = then(
        &chat,
        &rounds,
        "[The user stopped this reply before it finished.]",
        "go on",
    );
    let mut second = opened(&chat, 160_000, Some(first.remember()));
    let later = worked(&mut second, &[], CLAUDE);
    let last = sent.last().unwrap();
    assert_eq!(shared(last, &later[0]), last.len());
    assert!(later[0].concat().contains("NOTE_2"));
}

#[test]
fn a_new_task_lets_go_of_the_last_one_and_a_related_one_keeps_it() {
    let chat = [user(
        "explain what the parser in this project does with comments",
    )];
    let rounds = reads(0..12, 4_000);
    let run = |next: &str, cold: bool| {
        let mut first = opened(&chat, 160_000, None);
        worked(&mut first, &rounds, CLAUDE);
        let mut memory = first.remember();
        if cold {
            memory.sent = None;
        }
        let chat = then(&chat, &rounds, "It drops them.", next);
        let mut second = opened(&chat, 160_000, Some(memory));
        let frames = worked(&mut second, &reads(20..60, 1_000), CLAUDE);
        let shown = |frame: &[String]| {
            (0..12)
                .filter(|i| frame.concat().contains(&format!("1: src/f{i}.rs")))
                .count()
        };
        (shown(&frames[0]), shown(frames.last().unwrap()), frames)
    };
    let new = "write a poem about the sea for the project's home page, please";
    // The service still holds the last request: nothing changes at once, and soon the
    // rent of what is no longer used has paid for folding it.
    let (at_first, at_last, frames) = run(new, false);
    assert_eq!(at_first, 12);
    assert!(at_last <= 4, "{at_last}");
    assert!(
        frames
            .last()
            .unwrap()
            .concat()
            .contains("[tool:0] read_file src/f0.rs")
    );
    // It has forgotten it: the next frame is sent whole in any case.
    let (at_first, ..) = run(new, true);
    assert!(at_first <= 8, "{at_first}");
    // Work on the same files goes on with them in view.
    for next in [
        "continue",
        "继续",
        "why does f7.rs return early when a comment is not closed?",
    ] {
        let (_, at_last, _) = run(next, false);
        assert_eq!(at_last, 12, "{next}");
    }
}

#[test]
fn folding_only_adds_to_the_folded_part_and_pays_for_itself() {
    let chat = [user(
        "read every file of this project, one after the other, and list its types",
    )];
    let rounds = reads(0..240, 6_000);
    let mut timeline = opened(&chat, 160_000, None);
    let cost = |cache: Cache| {
        let mut timeline = opened(&chat, 160_000, None);
        let sent = worked(&mut timeline, &rounds, cache);
        let size = |messages: &[String]| messages.iter().map(|m| m.len() / 4).sum::<usize>() as f64;
        let (mut paid, mut whole, mut all) = (0., 0., 0.);
        let (mut folds, mut relaid) = (0, 0);
        for pair in sent.windows(2) {
            let same = shared(&pair[0], &pair[1]);
            let (read, write) = (cache.price.read as f64, cache.price.write as f64);
            paid += size(&pair[1][..same]) * read + size(&pair[1][same..]) * write;
            all += 1_600.;
            whole += all * read + 1_600. * write;
            if same < pair[0].len() {
                folds += 1;
                // The request and the first lines stay as they were, or all is new.
                relaid += usize::from(same < 3);
            }
        }
        (paid / whole, folds, relaid, sent)
    };
    let (share, folds, relaid, sent) = cost(CLAUDE);
    assert!(share < 0.55, "{share}");
    assert!((5..40).contains(&folds), "{folds}");
    assert!(relaid * 2 <= folds, "{relaid} of {folds}");
    // The request is there in every frame, and so is the newest round, in full.
    for (i, frame) in sent.iter().enumerate() {
        let text = frame.concat();
        assert_eq!(text.matches("one after the other").count(), 1);
        if i > 0 {
            assert!(
                frame
                    .last()
                    .unwrap()
                    .contains(&format!("1: src/f{}.rs", i - 1))
            );
        }
    }
    // Every older call has its line.
    let last = sent.last().unwrap().concat();
    assert!(last.contains("[tool:0] read_file src/f0.rs"), "{last}");
    assert!(last.contains("[note:150] NOTE_150"), "{last}");
    // Where reading from the cache costs nothing, only the size of the frame matters.
    let free = Cache {
        price: CachePrice {
            read: 0,
            write: 1000,
        },
        ..CLAUDE
    };
    let (_, fewer, _, sent) = cost(free);
    assert!(fewer < folds, "{fewer} against {folds}");
    assert!(sent.iter().all(|frame| frame.concat().len() / 4 < 150_000));
    worked(&mut timeline, &[], CLAUDE);
}

#[test]
fn the_ledger_says_where_the_work_stands() {
    let edit = |path: &str| {
        recorded(
            "",
            &[(
                "edit_file",
                json!({"path": path, "old_text": "a", "new_text": "b"}),
                json!({"path": path}).to_string(),
            )],
        )
    };
    let test = |exit: i64, last: &str| {
        let stdout = format!("{}\n{last}", "x".repeat(4_000));
        recorded(
            "",
            &[(
                "run_command",
                json!({"command": "cargo test"}),
                json!({"stdout": stdout, "stderr": "", "exit_code": exit}).to_string(),
            )],
        )
    };
    let start = |id: &str| {
        (
            "start_process",
            json!({"command": format!("serve {id}")}),
            json!({"session_id": id, "status": "running"}).to_string(),
        )
    };
    let stop = (
        "stop_process",
        json!({"session_id": "one"}),
        json!({"status": "stopped"}).to_string(),
    );
    let mut rounds = vec![
        edit("src/a.rs"),
        test(101, "test result: FAILED"),
        recorded("", &[start("one"), start("two"), stop]),
        edit("src/b.rs"),
        edit("src/a.rs"),
        test(0, "test result: ok"),
    ];
    rounds.extend(reads(0..40, 12_000));
    let mut timeline = opened(
        &[user("fix the failing test and keep the server running")],
        160_000,
        None,
    );
    let sent = worked(&mut timeline, &rounds, CLAUDE);
    let frame = sent.last().unwrap();
    let ledger = frame
        .iter()
        .find(|m| m.contains("Where the work on this request stood"))
        .unwrap();
    assert!(
        ledger.contains("Files changed so far, the latest first: src/a.rs (2 times, last tool:6), src/b.rs (tool:5)"),
        "{ledger}"
    );
    assert!(
        ledger.contains("Last run: [tool:7] run_command `cargo test` -> exit 0"),
        "{ledger}"
    );
    assert!(!ledger.contains("exit 101"), "{ledger}");
    assert!(
        ledger.contains("Started and not stopped: two `serve two`"),
        "{ledger}"
    );
    assert!(!ledger.contains("serve one"), "{ledger}");
}

#[test]
fn only_the_latest_pictures_are_sent_and_dropping_them_is_rare() {
    let mut timeline = opened(
        &[user("compare the screenshots of every page, one by one")],
        160_000,
        None,
    );
    let mut dropped = 0;
    let mut last: Vec<String> = Vec::new();
    for i in 0..12 {
        timeline.plan(1., CLAUDE);
        let (messages, _) = timeline.messages();
        let sent = messages.iter().map(|m| m.attachments.len()).sum::<usize>();
        assert!(sent <= MAX_IMAGES, "{sent}");
        assert!(sent >= i.min(KEPT_IMAGES), "{sent} of {i}");
        let frame = encoded(&messages);
        dropped += usize::from(shared(&last, &frame) < last.len());
        last = frame;
        let (index, first) = timeline.next();
        let shot = Attachment {
            id: format!("shot{i}"),
            name: format!("{i}.png"),
            media_type: "image/png".into(),
            byte_len: 4,
            path: None,
            data: Some(vec![1, 2, 3, 4].into()),
        };
        let path = format!("shots/{i}.png");
        let exchange = Exchange::new(
            first,
            call(i, "view_image", json!({"path": path})),
            json!({"path": path}).to_string(),
            4096,
        );
        timeline.push(Round::new(
            index,
            said(""),
            vec![exchange.with_image(Some(shot))],
        ));
    }
    assert!(dropped <= 4, "{dropped}");
    let text = last.concat();
    assert!(
        text.contains("No longer sent, as only the latest images are: [tool:0] shots/0.png"),
        "{text}"
    );
    // Kept for the next request, they take no memory once they are not sent.
    let held = timeline.remember();
    let data = held.live.iter().filter_map(|item| match item {
        Item::Round(round) => round.exchanges[0].image.as_ref(),
        _ => None,
    });
    assert!(data.filter(|image| image.data.is_some()).count() <= MAX_IMAGES);
}

#[test]
fn a_frame_gets_shorter_step_by_step_until_nothing_is_left_to_shorten() {
    let mut chat = Vec::new();
    for i in 0..30 {
        chat.push(user(&format!("earlier request {i} {}", "r".repeat(3_000))));
        chat.push(assistant(&format!(
            "earlier reply {i} {}",
            "s".repeat(3_000)
        )));
    }
    chat.push(user(
        "read the files and tell me which of them are never used",
    ));
    let mut timeline = opened(&chat, 160_000, None);
    let output = "长日志😀".repeat(1_000);
    let mut rounds = reads(0..9, 2_000);
    rounds.push(recorded(
        "",
        &[("run_command", json!({"command": "x"}), output.clone())],
    ));
    worked(&mut timeline, &rounds, CLAUDE);
    let size = |timeline: &Timeline| {
        let (messages, _) = timeline.messages();
        body_tokens(&inference::request_body(&Settings::default(), &messages))
    };
    let mut sizes = vec![size(&timeline)];
    while timeline.tighten() {
        sizes.push(size(&timeline));
        assert!(sizes.len() < 60, "{sizes:?}");
        let (messages, _) = timeline.messages();
        assert!(
            messages
                .iter()
                .any(|m| m.content.contains("which of them are never used"))
        );
    }
    assert!(sizes.windows(2).all(|pair| pair[1] <= pair[0]), "{sizes:?}");
    assert!(*sizes.last().unwrap() < 4_000, "{sizes:?}");
    // What it no longer shows is still there.
    assert_eq!(read_all(&timeline, "tool:9", 4096), output);
}

/// What the current request is sent with once everything before it is folded.
fn all_folded(chat: &[Message], input: usize) -> String {
    let mut timeline = opened(chat, input, None);
    let own = timeline.own;
    timeline.section = Section::lay_out(&timeline.items, own, own, timeline.limits);
    timeline.cut = Cut::new(own);
    let (messages, _) = timeline.messages();
    let texts: Vec<&str> = messages.iter().map(|m| m.content.as_str()).collect();
    texts.join("\n\n")
}

#[test]
fn the_latest_requests_stay_in_full_and_older_ones_become_an_index() {
    let chat = [
        user("OLDEST_REQUEST rename the parser"),
        recorded("", &[read("a.rs", 5), read("b.rs", 5)]),
        assistant(&format!(
            "Renamed it in two files. {} OLDEST_END",
            "r".repeat(400)
        )),
        user("OLD_REQUEST that failed"),
        recorded("", &[read("c.rs", 5)]),
        user("MIDDLE_REQUEST list the tests"),
        assistant("MIDDLE_REPLY there are three"),
        user("LATEST_REQUEST suggest two fixes"),
        recorded("LATEST_NOTE", &[read("d.rs", 5)]),
        assistant("LATEST_REPLY first, second"),
        user("CURRENT_REQUEST expand the second one"),
    ];
    let frame = all_folded(&chat, 100_000);
    // The last two requests keep their replies, so a follow-up such as "expand the
    // second one" needs no recall.
    for text in [
        "\n\nMIDDLE_REQUEST list the tests\n\nMIDDLE_REPLY there are three\n\n",
        "LATEST_REQUEST suggest two fixes\n\n[Janus] Tool calls made here",
        "[note:2] LATEST_NOTE\n[tool:3] read_file d.rs (1 lines)\n\nLATEST_REPLY first, second\n\n",
        "CURRENT_REQUEST expand the second one",
    ] {
        assert!(frame.contains(text), "{text}: {frame}");
    }
    // The older ones are index lines that say what came of them.
    assert!(
        frame.contains(
            "[request:0] OLDEST_REQUEST rename the parser (reply: Renamed it in two files. rrr"
        ),
        "{frame}"
    );
    assert!(frame.contains("…; tool:0 to tool:1)"), "{frame}");
    assert!(!frame.contains("OLDEST_END"), "{frame}");
    assert!(
        frame.contains("[request:1] OLD_REQUEST that failed (no reply; tool:2)"),
        "{frame}"
    );
}

/// `count` questions with an answer of `words` words each, then `next`.
fn answered(count: usize, words: usize, next: &str) -> Vec<Message> {
    let mut chat = Vec::new();
    for i in 0..count {
        chat.push(user(&format!("QUESTION_{i} about part {i} of it")));
        let answer = format!("ANSWER_{i} {}END_{i}", "word ".repeat(words));
        chat.push(assistant(&answer));
    }
    chat.push(user(next));
    chat
}

#[test]
fn old_answers_become_index_lines_when_nothing_is_held_of_them() {
    let next = "Write everything we found out so far down in a new document.";
    let chat = answered(40, 600, next);
    let mut timeline = opened(&chat, 200_000, None);
    let first = worked(&mut timeline, &[], CLAUDE).pop().unwrap();
    let all = first.concat();
    for i in 0..40 {
        assert!(all.contains(&format!("QUESTION_{i} about")), "{i}: {all}");
        assert!(all.contains(&format!("ANSWER_{i} ")), "{i}: {all}");
    }
    assert!(!all.contains("END_0") && !all.contains("END_20"), "{all}");
    // The latest are what a request most likely means.
    assert!(all.contains("END_38") && all.contains("END_39"), "{all}");
    let full: usize = chat.iter().map(|m| m.content.len()).sum();
    assert!(all.len() < full / 2, "{} of {full}", all.len());
    // What was shortened is still there.
    let answer = read_all(&timeline, "request:0", 4096);
    assert!(answer.contains("ANSWER_0") && answer.contains("END_0"));
    // From then on requests only add to what the service holds.
    let chat = then(
        &chat,
        &[],
        "Written.",
        "And now shorten its second part a little.",
    );
    let mut timeline = opened(&chat, 200_000, Some(timeline.remember()));
    let second = worked(&mut timeline, &[], CLAUDE).pop().unwrap();
    assert_eq!(shared(&first, &second), first.len());
}

#[test]
fn replies_in_the_index_get_shorter_as_it_fills() {
    let shown = |count| {
        let chat = answered(count, 600, "What does the last one mean for the first one?");
        let frame = all_folded(&chat, 100_000);
        let line = frame.lines().find(|line| line.starts_with("[request:0]"));
        line.unwrap().matches("word").count()
    };
    assert!((60..=64).contains(&shown(4)), "{}", shown(4));
    assert!((28..=32).contains(&shown(100)), "{}", shown(100));
}

#[test]
fn a_request_the_cut_falls_into_is_not_yet_past() {
    let chat = [
        user("OLDEST_REQUEST rename the parser"),
        recorded("", &[read("a.rs", 5)]),
        recorded("", &[read("b.rs", 5)]),
        assistant("Renamed it."),
        user("second"),
        assistant("ok"),
        user("third"),
        assistant("ok"),
        user("now look at the documentation of the whole project"),
    ];
    let mut timeline = opened(&chat, 100_000, None);
    timeline.section = Section::lay_out(&timeline.items, 2, timeline.own, timeline.limits);
    timeline.cut = Cut::new(2);
    let (messages, _) = timeline.messages();
    let frame = encoded(&messages).concat();
    // Its reply follows, so no list of what is over may say that it got none.
    assert!(!frame.contains("no reply"), "{frame}");
    assert_eq!(messages[1].content, "OLDEST_REQUEST rename the parser");
    assert!(
        messages[2]
            .content
            .ends_with("[tool:0] read_file a.rs (1 lines)")
    );
    assert!(messages[4].content.contains("Renamed it."), "{frame}");
}

#[test]
fn no_earlier_request_is_dropped_however_long_the_conversation() {
    // Forty long earlier requests overflow the index budget: the first ones, where a
    // conversation's rules are usually given, and the newest are listed, the ones
    // between summarized in one line, and every one is still found by search and by
    // reference.
    let filler = "x".repeat(1100);
    let mut chat = Vec::new();
    for i in 0..40 {
        chat.push(user(&match i {
            0 => format!("RULE_SENTINEL: every new error code goes in ORD-7xxx. {filler}"),
            _ => format!("routine request {i} {filler}"),
        }));
        chat.push(assistant(&format!("done {i}")));
    }
    chat.push(user("CURRENT_REQUEST what rules did we agree on?"));
    let frame = all_folded(&chat, 24_000);
    // The index is bounded: the middle is summarized in one line, not listed.
    assert!(frame.contains("requests, not listed"), "{frame}");
    assert!(frame.contains("[request:0] RULE_SENTINEL"), "{frame}");
    assert!(frame.contains("routine request 37"), "{frame}");
    let listed = (0..38)
        .filter(|i| frame.contains(&format!("[request:{i}] ")))
        .count();
    assert!((5..38).contains(&listed), "{listed}");
    assert!(frame.len() < 30_000, "{}", frame.len());
    let timeline = opened(&chat, 24_000, None);
    let found = recall(&timeline, json!({"query": "rule_sentinel"}), 4096);
    assert_eq!(found["total_matches"], 1, "{found}");
    assert_eq!(found["matches"][0]["ref"], "request:0", "{found}");
    assert!(read_all(&timeline, "request:20", 4096).contains("routine request 20"));
}

#[test]
fn a_rule_given_long_ago_is_listed_in_full() {
    // The rule's key part sits past the first 120 characters, as in a measured session
    // that forgot "Since 3.5:" because its index line was cut there.
    let rule = "New team rule starting today, please remember it: every new public function you \
                add must have a docstring that starts with \"Since 3.5:\". Just acknowledge.";
    let mut chat = vec![user(rule), assistant("Acknowledged.")];
    for i in 0..40 {
        chat.push(user(&format!("routine request {i}")));
        chat.push(assistant("ok"));
    }
    chat.push(user("add a function"));
    let frame = all_folded(&chat, 24_000);
    assert!(
        frame.contains("starts with \"Since 3.5:\". Just acknowledge."),
        "{frame}"
    );
    assert!(
        frame.contains("still hold unless a later request replaced them"),
        "{frame}"
    );
}

#[test]
fn a_repeated_request_is_listed_once() {
    let mut chat = Vec::new();
    for i in 0..6 {
        chat.push(user("Next support ticket: triage it."));
        chat.push(assistant(&format!("Severity: S{}", i % 4 + 1)));
    }
    chat.push(user("now"));
    let frame = all_folded(&chat, 100_000);
    assert!(
        frame.contains("[request:0] Next support ticket: triage it. (reply: Severity: S1)"),
        "{frame}"
    );
    assert!(
        frame.contains("[request:3] same request as request:0 (reply: Severity: S4)"),
        "{frame}"
    );
    assert_eq!(
        frame.matches("Next support ticket: triage it.").count(),
        3,
        "{frame}"
    );
}

#[test]
fn a_task_continued_again_and_again_stays_in_full() {
    // Requests that only say to go on leave the task they go on with in full, its lists
    // and code intact, however many of them there are.
    let steps: String = (1..=60)
        .map(|i| format!("- step {i}: implement handler_{i} in `src/h{i}.rs`\n"))
        .collect();
    let task = format!("Build the API:\n{steps}```toml\n[server]\nport = 8123\n```\n");
    assert!(task.chars().count() > 1200);
    let mut chat = vec![
        user(&task),
        assistant("[This request ended with an error before a reply.]"),
    ];
    for _ in 0..3 {
        chat.push(user("Continue"));
        chat.push(assistant("Did a few more."));
    }
    chat.push(user("Continue"));
    let frame = all_folded(&chat, 100_000);
    for kept in [
        "- step 60: implement handler_60",
        "port = 8123",
        "request:0, in full",
    ] {
        assert!(frame.contains(kept), "{kept}: {frame}");
    }
    // A request with a task of its own needs nothing more.
    *chat.last_mut().unwrap() = user("Now write the README for the new handlers of this API");
    assert!(!all_folded(&chat, 100_000).contains("in full:"));
}

#[test]
fn calls_recorded_without_their_ids_are_never_sent_as_calls() {
    let mut old = recorded("", &[read("a.rs", 50)]);
    old.replay.as_mut().unwrap().turn.calls[0].id.clear();
    let chat = [user("read a.rs"), old, assistant("read"), user("continue")];
    let mut timeline = opened(&chat, 160_000, None);
    let frame = worked(&mut timeline, &[], CLAUDE).pop().unwrap().concat();
    assert!(!frame.contains("tool_calls"), "{frame}");
    assert!(
        frame.contains("[tool:0] read_file a.rs (1 lines)"),
        "{frame}"
    );
}

#[test]
fn whatever_the_conversation_every_frame_holds_what_it_must() {
    // A small generator of conversations: requests, rounds, replies and pauses of every
    // size, on windows from tiny to large, at every price.
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut random = move |below: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % below as u64) as usize
    };
    for case in 0..60 {
        let input = [9_000, 16_000, 32_000, 100_000, 400_000][random(5)];
        let price = [(0, 1000), (20, 1000), (50, 1250), (100, 1000), (1000, 1000)][random(5)];
        let cache = Cache {
            price: CachePrice {
                read: price.0,
                write: price.1,
            },
            lifetime: Duration::from_secs([0, 300][random(2)]),
        };
        let mut chat: Vec<Message> = Vec::new();
        let mut memory = None;
        let mut calls = 0;
        for request in 0..1 + random(5) {
            let asked = match random(3) {
                0 => "继续".to_owned(),
                _ => format!("REQUEST_{request} {}", "描述 details ".repeat(random(60))),
            };
            chat.push(user(&asked));
            let mut timeline = opened(&chat, input, memory.take());
            let mut cut = timeline.cut.at;
            for round in 0..random(25) {
                timeline.plan(1., cache);
                let (messages, marks) = timeline.messages();
                timeline.sending();
                assert!(timeline.cut.at >= cut, "case {case}: the cut went back");
                cut = timeline.cut.at;
                assert!(marks.iter().all(|&at| at + 1 < messages.len()));
                assert!(marks.len() <= 2);
                let text = messages
                    .iter()
                    .map(|m| m.content.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                assert!(text.contains(&asked), "case {case}: the request is gone");
                // Every call is in view: in full, as a line, or as one of a range.
                let whole: HashSet<usize> = timeline.items[cut..]
                    .iter()
                    .filter_map(|item| match item {
                        Item::Round(round) => Some(&round.exchanges),
                        _ => None,
                    })
                    .flatten()
                    .map(|exchange| exchange.index)
                    .collect();
                let mut ranges = Vec::new();
                for line in text.lines() {
                    for (from, to) in [("[tool:", "] to [tool:"), ("; tool:", " to tool:")] {
                        if let Some((a, b)) = line.split_once(to) {
                            let number = |text: &str| {
                                text.chars()
                                    .take_while(char::is_ascii_digit)
                                    .collect::<String>()
                                    .parse::<usize>()
                                    .ok()
                            };
                            let start = a.rsplit(from).next().and_then(number);
                            ranges.extend(start.zip(number(b)));
                        }
                    }
                }
                let hidden = timeline
                    .section
                    .messages()
                    .iter()
                    .any(|m| m.content.contains("requests, not listed"));
                for i in 0..calls {
                    assert!(
                        whole.contains(&i)
                            || text.contains(&format!("[tool:{i}]"))
                            || ranges.iter().any(|&(a, b)| (a..=b).contains(&i))
                            || hidden,
                        "case {case}, round {round}: tool:{i} is nowhere in {text}"
                    );
                }
                let made = 1 + random(3);
                let new: Vec<_> = (0..made)
                    .map(|i| read(&format!("src/f{}.rs", calls + i), random(9_000)))
                    .collect();
                let new = recorded(&"note ".repeat(random(300)), &new);
                let share = timeline.share(made);
                let Replay { turn, results } = new.replay.clone().unwrap();
                let exchanges = turn
                    .calls
                    .iter()
                    .zip(results)
                    .enumerate()
                    .map(|(i, (call, result))| {
                        let call = ToolCall {
                            index: call.index,
                            id: call.id.clone(),
                            name: call.name.clone(),
                            arguments: call.arguments.clone(),
                        };
                        Exchange::new(calls + i, call, result, share)
                    })
                    .collect();
                let (index, _) = timeline.next();
                timeline.push(Round::new(
                    index,
                    RecordedTurn {
                        calls: Vec::new(),
                        ..turn
                    },
                    exchanges,
                ));
                calls += made;
                chat.push(new);
            }
            if random(4) > 0 {
                memory = Some(timeline.remember());
            }
            chat.push(assistant(&"answer ".repeat(1 + random(200))));
        }
    }
}
