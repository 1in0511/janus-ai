use super::*;
use crate::domain::SYSTEM;

#[test]
fn action_positions_are_captured_once_and_preserved_during_later_updates() {
    use crate::domain::execution::{Step, StepKind, StepStatus};
    let mut chat = Chat::new(1);
    chat.begin("Test timeline".into());
    chat.start_trace(1);
    let mut model = Step::new("model:1".into(), StepKind::Model, "Model".into());
    chat.update_step(1, model.clone());
    chat.messages[1].content = "先说明，再操作。".into();
    let offset = chat.messages[1].content.len();
    let mut tool = Step::new("tool:1:0".into(), StepKind::Tool, "读取文件".into());
    chat.update_step(1, tool.clone());
    chat.messages[1].content.push_str("\n\n操作后的说明。");
    model.finish(StepStatus::Completed, "模型已完成");
    tool.finish(StepStatus::Completed, "工具已完成");
    chat.update_step(1, model);
    chat.update_step(1, tool);
    assert_eq!(chat.traces[0].steps[0].text_offset, Some(0));
    assert_eq!(chat.traces[0].steps[1].text_offset, Some(offset));
    let mut value = serde_json::to_value(&chat.traces[0].steps[1]).unwrap();
    value.as_object_mut().unwrap().remove("text_offset");
    assert_eq!(
        serde_json::from_value::<Step>(value).unwrap().text_offset,
        None
    );
}

#[test]
fn answered_questions_remain_in_followup_context_and_are_removed_on_edit() {
    use crate::domain::execution::{Step, StepKind, StepStatus};
    let questions = r#""questions":[{"id":"language","question":"Choose language"}]"#;
    let answers =
        r#""answers":[{"id":"language","selected":["Rust"],"text":"with tests"}],"skipped":false"#;
    // The questions are in the call; earlier versions wrote them in the result too.
    for output in [
        format!("{{{answers}}}"),
        format!("{{{questions},{answers}}}"),
    ] {
        let mut chat = Chat::new(1);
        chat.begin("Ask first".into());
        chat.start_trace(1);
        let mut step = Step::new("tool:1:0".into(), StepKind::Tool, "询问用户".into());
        step.arguments = format!("{{{questions}}}");
        step.output = output;
        step.finish(StepStatus::Completed, "已收到回答");
        chat.update_step(1, step);
        chat.messages.last_mut().unwrap().content = "Done".into();
        chat.finish(None);
        let saved = serde_json::to_string(&chat).unwrap();
        let mut restored: Chat = serde_json::from_str(&saved).unwrap();
        let followup = restored.begin("Continue".into());
        assert!(followup.iter().any(|m| m.role == Role::User
            && m.content.contains("Choose language")
            && m.content.contains("with tests")));
        restored.restart_from(0, "Start again").unwrap();
        let edited = restored.context();
        assert!(!edited.iter().any(|m| m.content.contains("with tests")));
    }
}

#[test]
fn context_is_preserved_and_retry_replaces_the_failed_turn() {
    let mut chat = Chat::new(1);
    let first = chat.begin("你好".into());
    assert_eq!(first.len(), 2);
    chat.messages.last_mut().unwrap().content = "你好，有什么可以帮你？".into();
    chat.finish(None);
    let second = chat.begin("继续".into());
    assert_eq!(second.len(), 4);
    assert_eq!(second[2].role, Role::Assistant);
    chat.finish(Some("断开".into()));
    chat.restart_from(2, "继续").unwrap();
    let retried = chat.context();
    assert_eq!(retried.len(), 4);
    assert_eq!(
        chat.messages.iter().filter(|m| m.content == "继续").count(),
        1
    );
}

#[test]
fn editing_an_earlier_turn_keeps_its_context_and_replaces_later_messages() {
    let mut chat = Chat::new(1);
    chat.begin("第一问".into());
    chat.messages.last_mut().unwrap().content = "第一答".into();
    chat.finish(None);
    chat.begin("第二问".into());
    chat.messages.last_mut().unwrap().content = "旧的第二答".into();
    chat.finish(None);
    chat.begin("第三问".into());
    chat.draft = "未发送的草稿".into();
    chat.restart_from(2, "  修改后的第二问  ").unwrap();
    let context = chat.context();
    assert_eq!(
        context
            .iter()
            .map(|m| m.content.as_str())
            .collect::<Vec<_>>(),
        [SYSTEM, "第一问", "第一答", "修改后的第二问"]
    );
    assert_eq!(chat.messages.len(), 4);
    assert_eq!(chat.messages[2].content, "修改后的第二问");
    assert_eq!(chat.messages[3].role, Role::Assistant);
    assert!(chat.messages[3].content.is_empty());
    assert_eq!(chat.draft, "未发送的草稿");
    assert!(chat.error.is_none());
    let previous = serde_json::to_string(&chat).unwrap();
    assert!(chat.restart_from(1, "不是用户消息").is_none());
    assert!(chat.restart_from(2, "  ").is_none());
    assert!(chat.restart_from(99, "不存在的消息").is_none());
    assert_eq!(serde_json::to_string(&chat).unwrap(), previous);
}

#[test]
fn editing_the_first_message_updates_only_an_automatic_title() {
    let mut chat = Chat::new(1);
    chat.begin("旧问题".into());
    chat.restart_from(0, "新问题").unwrap();
    assert_eq!(chat.title, "新问题");
    chat.title = "自定义标题".into();
    chat.restart_from(0, "再次修改").unwrap();
    assert_eq!(chat.title, "自定义标题");
}

#[test]
fn workspace_context_carries_earlier_text_but_never_replays_their_turns() {
    let mut fresh = Chat::new(1);
    let mut used = Chat::new(2);
    for chat in [&mut fresh, &mut used] {
        chat.set_workspace(Some(std::env::temp_dir()));
    }
    used.begin("unrelated old user message".into());
    used.append_answer("unrelated old answer");
    fresh.begin("current request".into());
    used.begin("current request".into());
    // A first request carries only itself.
    let fresh = fresh.context();
    assert_eq!(fresh.len(), 2);
    assert_eq!(fresh[1].content, "current request");
    // Later requests carry the earlier text, so the tool loop can index it. Without
    // tool steps behind a reply there is nothing else to carry.
    let used = used.context();
    let contents: Vec<&str> = used.iter().skip(1).map(|m| m.content.as_str()).collect();
    assert_eq!(
        contents,
        [
            "unrelated old user message",
            "unrelated old answer",
            "current request"
        ]
    );
    assert!(used.iter().all(|m| m.replay.is_none()));
    assert_eq!(used.last().unwrap().role, Role::User);
}

/// A chat in a folder with one request of two rounds, the second of them of two calls,
/// and the reply after them.
fn chat_with_rounds() -> Chat {
    use crate::domain::{
        execution::{Step, StepKind, StepStatus, StepUpdate},
        transcript::{RecordedCall, RecordedTurn},
    };
    let mut chat = Chat::new(1);
    chat.set_workspace(Some(std::env::temp_dir()));
    chat.begin("read the ticket".into());
    chat.start_trace(1);
    let rounds = [
        (
            "Looking it up.",
            vec![(
                "run_command",
                r#"{"command":"ticket next"}"#,
                "T-1055 by Kofi",
            )],
        ),
        (
            "",
            vec![
                (
                    "recall",
                    r#"{"query":"T-1055"}"#,
                    r#"{"matches":["T-1055 by Kofi"]}"#,
                ),
                ("read_file", r#"{"path":"a.rs"}"#, r#"{"content":"1: x"}"#),
            ],
        ),
    ];
    for (n, (text, calls)) in rounds.into_iter().enumerate() {
        let n = n + 1;
        let mut model = Step::new(format!("model:{n}"), StepKind::Model, "Model".into());
        chat.apply_step(1, StepUpdate::Snapshot(Box::new(model.clone())));
        chat.append_answer(text);
        model.turn = Some(RecordedTurn {
            origin: Some("the service".into()),
            text: text.into(),
            calls: calls
                .iter()
                .enumerate()
                .map(|(i, (name, arguments, _))| RecordedCall {
                    index: i as u64,
                    id: format!("call-{n}-{i}"),
                    name: (*name).into(),
                    arguments: (*arguments).into(),
                })
                .collect(),
            output: vec![serde_json::json!({"type": "thinking", "signature": "s"})],
            reasoning: None,
            note: None,
        });
        model.finish(StepStatus::Completed, "模型已完成");
        chat.update_step(1, model);
        for (i, (name, _, output)) in calls.into_iter().enumerate() {
            let mut tool = Step::new(format!("tool:{n}:{i}"), StepKind::Tool, name.into());
            tool.output = output.into();
            tool.result_confirmed = true;
            tool.finish(StepStatus::Completed, "完成");
            chat.update_step(1, tool);
        }
    }
    chat.append_answer("Severity: S2");
    chat.finish(None);
    chat
}

#[test]
fn a_workspace_chat_carries_every_round_of_an_earlier_reply_as_it_was() {
    let mut chat = chat_with_rounds();
    chat.begin("current request".into());
    let context = chat.context();
    let roles: Vec<_> = context.iter().map(|m| m.role.clone()).collect();
    assert_eq!(
        roles,
        [
            Role::System,
            Role::User,
            Role::Assistant,
            Role::Assistant,
            Role::Assistant,
            Role::User
        ]
    );
    let first = context[2].replay.as_ref().unwrap();
    assert!(context[2].content.is_empty());
    assert_eq!(first.turn.text, "Looking it up.");
    assert_eq!(first.turn.calls[0].id, "call-1-0");
    assert_eq!(first.turn.output.len(), 1);
    assert_eq!(first.results, ["T-1055 by Kofi"]);
    let second = context[3].replay.as_ref().unwrap();
    assert_eq!(
        second.results,
        [r#"{"matches":["T-1055 by Kofi"]}"#, r#"{"content":"1: x"}"#]
    );
    // What was said beside the calls belongs to their rounds; the rest is the reply.
    assert_eq!(context[4].content, "Severity: S2");
    assert!(context[4].replay.is_none());
    // The current request itself carries no replay.
    assert!(context[5].replay.is_none());
}

#[test]
fn a_part_the_output_limit_cut_off_is_a_round_of_its_own_when_work_followed_it() {
    use crate::domain::execution::{Step, StepKind, StepStatus};
    // The first of two rounds without its call: text that went on in the next one.
    let mut chat = chat_with_rounds();
    let steps = &mut chat.traces[0].steps;
    steps[0].turn.as_mut().unwrap().calls.clear();
    steps.retain(|step| !step.id.starts_with("tool:1"));
    chat.begin("current request".into());
    let context = chat.context();
    let first = context[2].replay.as_ref().unwrap();
    assert_eq!(first.turn.text, "Looking it up.");
    assert!(first.turn.calls.is_empty() && first.results.is_empty());
    assert_eq!(context[3].replay.as_ref().unwrap().turn.calls.len(), 2);
    assert_eq!(context[4].content, "Severity: S2");
    // Edited by hand, only the rounds that ran something are left.
    chat.messages[1].content = "Severity: S1".into();
    let context = chat.context();
    assert_eq!(context[2].replay.as_ref().unwrap().turn.calls.len(), 2);
    assert_eq!(context[3].content, "Severity: S1");
    // The last part is the reply itself, however many came before it.
    let mut chat = chat_with_rounds();
    let mut part = chat.traces[0].steps[0].clone();
    (part.id, part.text_offset) = ("model:3".into(), None);
    let turn = part.turn.as_mut().unwrap();
    turn.calls.clear();
    turn.text = "Severity: S2".into();
    chat.messages[1].content = "Looking it up.".into();
    chat.update_step(1, part);
    chat.append_answer("Severity: S2");
    let mut failed = Step::new("model:4".into(), StepKind::Model, "Model".into());
    failed.finish(StepStatus::Failed, "finish_reason=length");
    chat.update_step(1, failed);
    chat.begin("current request".into());
    let context = chat.context();
    assert_eq!(context.len(), 6);
    assert!(
        context[4]
            .content
            .starts_with("Severity: S2\n\n[This reply stopped at the model's output limit"),
        "{}",
        context[4].content
    );
}

#[test]
fn a_reply_edited_by_hand_goes_out_as_the_user_left_it() {
    let mut chat = chat_with_rounds();
    chat.messages[1].content = "Severity: S1, as I corrected it".into();
    chat.begin("current request".into());
    let context = chat.context();
    assert_eq!(context[4].content, "Severity: S1, as I corrected it");
    // The rounds are still there to be read, without the words that were edited and
    // without the blocks that only fit them.
    for round in [&context[2], &context[3]] {
        let turn = &round.replay.as_ref().unwrap().turn;
        assert!(turn.text.is_empty() && turn.output.is_empty() && turn.origin.is_none());
        assert!(!turn.calls.is_empty());
    }
    assert_eq!(
        context[2].replay.as_ref().unwrap().results,
        ["T-1055 by Kofi"]
    );
}

#[test]
fn tool_results_from_before_rounds_were_recorded_stay_reachable() {
    use crate::domain::execution::{Step, StepKind};
    let mut chat = Chat::new(1);
    chat.set_workspace(Some(std::env::temp_dir()));
    chat.begin("read the ticket".into());
    chat.start_trace(1);
    let mut step = Step::new(
        "tool:1:0".into(),
        StepKind::Tool,
        "run python3 tools/ticket.py next".into(),
    );
    step.arguments = r#"{"command":"python3 tools/ticket.py next"}"#.into();
    step.output = "Ticket T-1055 opened by Kofi Halvorsen".into();
    chat.update_step(1, step);
    chat.append_answer("Severity: S2");
    chat.begin("current request".into());
    let context = chat.context();
    let round = context[2].replay.as_ref().expect("tool results ride along");
    assert_eq!(round.results, ["Ticket T-1055 opened by Kofi Halvorsen"]);
    assert_eq!(
        round.turn.calls[0].arguments,
        r#"{"command":"python3 tools/ticket.py next"}"#
    );
    // The service never gave this call an id, so it can be read but not sent back.
    assert!(round.turn.calls[0].id.is_empty());
    assert_eq!(context[3].content, "Severity: S2");
    assert!(context.last().unwrap().replay.is_none());
}

#[test]
fn retracting_an_answer_truncates_it_and_pulls_its_steps_back_to_the_new_end() {
    use crate::domain::execution::{Step, StepKind, StepUpdate};
    let mut chat = Chat::new(1);
    chat.begin("go".into());
    chat.start_trace(1);
    chat.append_answer("kept ");
    let step = |id: &str| {
        StepUpdate::Snapshot(Box::new(Step::new(
            id.into(),
            StepKind::Model,
            String::new(),
        )))
    };
    chat.apply_step(1, step("model:1"));
    chat.append_answer("abandoned 中文");
    chat.apply_step(1, step("tool:1:0"));
    chat.retract_answer("abandoned 中文".len());
    assert_eq!(chat.messages.last().unwrap().content, "kept ");
    let offsets: Vec<_> = chat.traces[0].steps.iter().map(|s| s.text_offset).collect();
    assert_eq!(offsets, [Some(5), Some(5)]);
    // A count that would split a character, or reach past the reply, changes nothing.
    chat.append_answer("中");
    chat.retract_answer(1);
    chat.retract_answer(100);
    assert_eq!(chat.messages.last().unwrap().content, "kept 中");
}

#[test]
fn workspace_context_keeps_files_only_requests_and_what_unfinished_replies_said() {
    use crate::domain::{
        attachment::Attachment,
        execution::{Step, StepKind, StepStatus},
    };
    let mut chat = Chat::new(1);
    chat.set_workspace(Some(std::env::temp_dir()));
    chat.draft_attachments.push(Attachment {
        id: "a".into(),
        name: "spec.pdf".into(),
        media_type: "application/pdf".into(),
        byte_len: 1,
        path: None,
        data: None,
    });
    chat.begin(String::new());
    chat.append_answer("The spec asks for two endpoints.");
    // A request whose last model call failed after it had shown its progress.
    chat.draft_attachments
        .push(crate::domain::attachment::Attachment {
            id: "b".into(),
            name: "notes.txt".into(),
            media_type: "text/plain".into(),
            byte_len: 1,
            path: None,
            data: None,
        });
    chat.begin("build them".into());
    chat.start_trace(2);
    chat.append_answer("Created the first endpoint.");
    let mut model = Step::new("model:2".into(), StepKind::Model, "Model".into());
    model.finish(StepStatus::Failed, "连接中断");
    chat.update_step(2, model);
    chat.begin("continue".into());
    let contents: Vec<String> = chat
        .context()
        .into_iter()
        .skip(1)
        .map(|m| m.content)
        .collect();
    assert_eq!(
        contents,
        [
            "",
            "The spec asks for two endpoints.",
            "build them",
            "Created the first endpoint.\n\n[This request ended with an error before it finished.]",
            "continue",
        ]
    );
    // The earlier files ride along, for the tool loop to keep their text in reach.
    let sent: Vec<Vec<String>> = chat
        .context()
        .into_iter()
        .skip(1)
        .map(|m| m.attachments.into_iter().map(|file| file.name).collect())
        .collect();
    assert_eq!(sent[0], ["spec.pdf"]);
    assert_eq!(sent[2], ["notes.txt"]);
}

#[test]
fn a_request_that_fails_after_its_last_model_call_is_marked_unfinished_later() {
    use crate::domain::execution::{Step, StepKind, StepStatus};
    let mut chat = Chat::new(1);
    chat.set_workspace(Some(std::env::temp_dir()));
    chat.begin("refactor the module".into());
    chat.start_trace(1);
    chat.append_answer("Moved the parser out.");
    let mut model = Step::new("model:1".into(), StepKind::Model, "Model".into());
    model.finish(StepStatus::Completed, "");
    chat.update_step(1, model);
    // The model call went through; the request failed after it, at the round limit.
    chat.finish(Some("reached the round limit".into()));
    chat.begin("go on".into());
    let reply = &chat.context()[2];
    assert_eq!(
        reply.content,
        "Moved the parser out.\n\n[This request ended with an error before it finished.]"
    );
    // A failure its own steps already show is not recorded twice.
    let steps = chat.traces[0].steps.len();
    chat.finish(Some("again".into()));
    assert_eq!(chat.traces[0].steps.len(), steps);
}

#[test]
fn a_reply_cut_off_at_the_output_limit_tells_the_model_to_write_in_parts() {
    use crate::domain::execution::{Step, StepKind, StepStatus};
    let limit = "模型输出达到长度限制（finish_reason=length），本轮未完成，未执行本轮工具。";
    let mut chat = Chat::new(1);
    chat.set_workspace(Some(std::env::temp_dir()));
    chat.begin("write the report generator".into());
    chat.start_trace(1);
    chat.append_answer("Writing the generator now.");
    let mut model = Step::new("model:1".into(), StepKind::Model, "Model".into());
    model.finish(StepStatus::Failed, limit);
    chat.update_step(1, model);
    chat.begin("go on".into());
    let context = chat.context();
    let note = "[This reply stopped at the model's output limit before it finished, so a tool call it was still writing did not run. Keep each reply shorter: write a long file in parts, with write_file and append set to true for each part after the first.]";
    assert_eq!(
        context[2].content,
        format!("Writing the generator now.\n\n{note}")
    );
    // Any other failure keeps the usual note.
    chat.traces[0].steps[0].detail = "连接中断".into();
    assert_eq!(
        chat.context()[2].content,
        "Writing the generator now.\n\n[This request ended with an error before it finished.]"
    );
}

#[test]
fn chats_match_their_title_or_messages_ignoring_letter_case() {
    let mut chat = Chat::new(1);
    chat.title = "Deploy notes".into();
    chat.messages
        .push(Message::text(Role::User, "部署到 Staging 之前先跑迁移"));
    for needle in ["deploy", "NOTES", "staging", "跑迁移", "到 st"] {
        assert!(chat.matches(needle), "{needle}");
    }
    for needle in ["production", "迁移到", "stagingg"] {
        assert!(!chat.matches(needle), "{needle}");
    }
    assert!(super::contains_ignoring_case("abc", ""));
    assert!(!super::contains_ignoring_case("ab", "abc"));
    // Letters with case beyond English, a character at a time.
    for (haystack, needle) in [
        ("Élan vital", "élan"),
        ("Привет, мир", "привет"),
        ("ΣΟΦΙΑ", "σοφια"),
        ("ＡＢＣ 全角", "ａｂｃ"),
        ("STRAẞE", "straße"),
    ] {
        assert!(super::contains_ignoring_case(haystack, needle), "{needle}");
    }
    assert!(!super::contains_ignoring_case("Привет", "пока"));
    assert!(!super::contains_ignoring_case("Пр", "привет"));
    // A letter whose other case takes more bytes is found where it is: the ohm sign,
    // whose lower case is omega's.
    let text = "1 \u{2126}hm";
    assert_eq!(
        super::find_ignoring_case(text, "Ωhm", 0),
        Some(2..text.len())
    );
    assert_eq!(super::find_ignoring_case("ébé", "É", 2), Some(3..5));
}

#[test]
fn chats_match_the_name_of_their_workspace_folder_but_not_its_parents() {
    let mut chat = Chat::new(1);
    chat.title = "Fix the login bug".into();
    let parent = std::env::temp_dir().join("Clients");
    chat.set_workspace(Some(parent.join("Billing-API")));
    assert!(chat.matches("billing"));
    assert!(!chat.matches("clients"));
    chat.set_workspace(None);
    assert!(!chat.matches("billing"));
}

#[test]
fn a_chat_reads_as_markdown_with_who_wrote_each_message() {
    let mut chat = Chat::new(1);
    chat.title = "  Plan: v2/launch?  ".into();
    chat.messages.push(Message::text(Role::System, "hidden"));
    let mut question = Message::text(Role::User, "What ships first?\n");
    question
        .attachments
        .push(crate::domain::attachment::Attachment {
            id: "a".into(),
            name: "roadmap.pdf".into(),
            media_type: "application/pdf".into(),
            byte_len: 3,
            path: None,
            data: None,
        });
    chat.messages.push(question);
    chat.messages
        .push(Message::text(Role::Assistant, "Search, then **export**."));
    assert_eq!(
        chat.markdown(),
        "# Plan: v2/launch?\n\n## 你\n\nWhat ships first?\n\n- 附件：roadmap.pdf\n\n## Janus\n\nSearch, then **export**.\n"
    );
    assert_eq!(chat.markdown_file_name(), "Plan- v2-launch-.md");
    chat.instructions = "Be brief.\n\nNo tables.".into();
    assert!(chat.markdown().starts_with(
        "# Plan: v2/launch?\n\n> **对话指令**\n> Be brief.\n>\n> No tables.\n\n## 你\n"
    ));
    chat.title = " ..  ".into();
    assert_eq!(chat.markdown_file_name(), "Janus.md");
}

#[test]
fn a_branch_keeps_the_chat_up_to_a_reply_and_leaves_the_original_alone() {
    use crate::domain::execution::{Step, StepKind, StepStatus};
    let mut chat = Chat::new(1);
    chat.workspace = Some(std::env::temp_dir());
    chat.begin("第一问".into());
    chat.title = "Plan".into();
    chat.start_trace(1);
    let mut step = Step::new("tool:1".into(), StepKind::Tool, "读取".into());
    step.finish(StepStatus::Completed, "完成");
    chat.update_step(1, step);
    chat.messages[1].content = "第一答".into();
    chat.finish(None);
    chat.begin("第二问".into());
    chat.start_trace(2);
    chat.messages[3].content = "第二答".into();
    chat.finish(None);
    chat.draft = "草稿".into();
    chat.instructions = "Answer as a ship's cook.".into();
    let before = serde_json::to_value(&chat).unwrap();

    let branch = chat.branch(9, 1).unwrap();
    assert_eq!(branch.id, 9);
    assert_eq!(branch.instructions, "Answer as a ship's cook.");
    assert_eq!(branch.title, "Plan（分支）");
    assert_eq!(
        branch
            .messages
            .iter()
            .map(|m| m.content.as_str())
            .collect::<Vec<_>>(),
        ["第一问", "第一答"]
    );
    assert_eq!(
        branch.traces.len(),
        1,
        "the first reply's tool record comes along"
    );
    assert_eq!(branch.traces[0].steps[0].id, "tool:1");
    assert_eq!(branch.workspace, chat.workspace);
    assert!(branch.draft.is_empty() && !branch.pinned);
    // The next request continues from the copied history.
    let mut branch = branch;
    let context = branch.begin("另一条路".into());
    assert_eq!(
        context
            .iter()
            .map(|m| m.content.as_str())
            .collect::<Vec<_>>(),
        [SYSTEM, "第一问", "第一答", "另一条路"]
    );
    assert_eq!(serde_json::to_value(&chat).unwrap(), before);
    assert!(chat.branch(9, 4).is_none());
}

#[test]
fn a_title_taken_from_a_message_folds_its_line_breaks_and_spaces() {
    let mut chat = Chat::new(1);
    chat.begin("  Fix   the\nlogin\tbug\n\nplease, it fails on every second try".into());
    assert_eq!(chat.title, "Fix the login bug please,");
    let mut long = Chat::new(2);
    long.begin("abcdefghijklmnopqrstuvwxyz0123".into());
    assert_eq!(long.title, "abcdefghijklmnopqrstuvwxyz");
    chat.finish(None);
    // Editing the first message gives it a title from the new text.
    chat.restart_from(0, "Short\nquestion").unwrap();
    assert_eq!(chat.title, "Short question");
    // A title the user chose stays.
    chat.title = "My title".into();
    chat.finish(None);
    chat.restart_from(0, "Another one").unwrap();
    assert_eq!(chat.title, "My title");
}

#[test]
fn a_suggested_title_loses_thinking_labels_quotes_and_full_stops() {
    use super::tidy_title;
    for (text, title) in [
        ("Fix the login bug", "Fix the login bug"),
        (
            "\n  \"Fix the login bug.\"  \nBecause…",
            "Fix the login bug",
        ),
        (
            "<think>plan</think>\n**Title:** `Deploy notes`",
            "Deploy notes",
        ),
        ("标题：《修复登录问题》。", "修复登录问题"),
        ("# Rust   lifetimes\texplained!", "Rust lifetimes explained"),
    ] {
        assert_eq!(tidy_title(text).as_deref(), Some(title), "{text:?}");
    }
    let long = "word ".repeat(30);
    assert_eq!(tidy_title(&long).unwrap(), "word ".repeat(9).trim_end());
    let unbroken = "字".repeat(60);
    assert_eq!(tidy_title(&unbroken).unwrap().chars().count(), 48);
    for text in ["", "  \n ", "\"\"", "<think>only thinking</think>"] {
        assert_eq!(tidy_title(text), None, "{text:?}");
    }
}

#[test]
fn only_a_first_exchange_that_went_well_and_keeps_its_first_title_asks_for_a_name() {
    let mut chat = Chat::new(1);
    assert!(chat.title_request().is_none());
    chat.begin("How do I\nrotate logs?".into());
    assert!(chat.title_request().is_none(), "no reply yet");
    chat.append_answer("Use logrotate.");
    chat.finish(None);
    assert_eq!(
        chat.title_request(),
        Some(("How do I\nrotate logs?".into(), "Use logrotate.".into()))
    );
    chat.title = "Logs".into();
    assert!(chat.title_request().is_none(), "renamed");
    chat.title = "How do I rotate logs?".into();
    chat.error = Some("timeout".into());
    assert!(chat.title_request().is_none(), "failed");
    chat.error = None;
    chat.begin("And weekly?".into());
    chat.append_answer("Set weekly.");
    chat.finish(None);
    assert!(chat.title_request().is_none(), "a later exchange");
}

#[test]
fn a_suggested_title_survives_regenerating_the_first_reply_but_not_editing_it() {
    let mut chat = Chat::new(1);
    chat.begin("How do I rotate logs?".into());
    chat.append_answer("Use logrotate.");
    chat.finish(None);
    assert!(chat.suggest_title(
        "How do I rotate logs?",
        "How do I rotate logs?",
        "Rotating logs".into()
    ));
    chat.restart_from(0, "How do I rotate logs?").unwrap();
    assert_eq!(chat.title, "Rotating logs");
    assert!(chat.title_generated);
    chat.restart_from(0, "Rotate logs weekly?").unwrap();
    assert_eq!(chat.title, "Rotate logs weekly?");
    assert!(!chat.title_generated);
    // A title the user chose stays through edits.
    chat.title = "Ops notes".into();
    chat.restart_from(0, "Rotate logs daily?").unwrap();
    assert_eq!(chat.title, "Ops notes");
}

#[test]
fn a_chat_named_before_its_first_message_keeps_the_name() {
    let mut chat = Chat::new(1);
    chat.title = "Alice role-play".into();
    chat.begin("You are Alice, a ship's cook.".into());
    assert_eq!(chat.title, "Alice role-play");
    chat.append_answer("Aye, what'll it be?");
    chat.finish(None);
    // The model is not asked for another.
    assert_eq!(chat.title_request(), None);
    // A chat still called as it started is named by its first message, in either
    // language.
    for start in ["新对话", "New chat"] {
        let mut chat = Chat::new(2);
        chat.title = start.into();
        chat.begin("Rotate logs weekly?".into());
        assert_eq!(chat.title, "Rotate logs weekly?");
    }
}

#[test]
fn only_a_reply_can_be_edited_in_place_and_never_to_nothing() {
    let mut chat = Chat::new(1);
    chat.begin("Question".into());
    chat.append_answer("Answer");
    chat.finish(None);
    let version = chat.revision();
    assert!(!chat.edit_reply(0, "Changed question"));
    assert!(!chat.edit_reply(1, "  \n"));
    assert!(!chat.edit_reply(1, "Answer\n"));
    assert!(!chat.edit_reply(5, "Anything"));
    assert_eq!(chat.revision(), version);
    assert!(chat.edit_reply(1, "A better answer\n"));
    assert_eq!(chat.messages[1].content, "A better answer");
    assert_eq!(chat.messages[0].content, "Question");
    assert!(chat.revision() > version);
}

#[test]
fn a_reply_with_tool_turns_goes_out_as_edited() {
    use crate::domain::execution::{Step, StepKind, StepStatus};
    use crate::domain::transcript::{RecordedCall, RecordedTurn};
    let mut chat = Chat::new(1);
    chat.begin("What time is it?".into());
    chat.start_trace(1);
    let mut model = Step::new("model:1".into(), StepKind::Model, "Model".into());
    chat.update_step(1, model.clone());
    chat.append_answer("Let me check the clock.");
    model.turn = Some(RecordedTurn {
        origin: None,
        text: "Let me check the clock.".into(),
        calls: vec![RecordedCall {
            index: 0,
            id: "call-1".into(),
            name: "clock".into(),
            arguments: "{}".into(),
        }],
        output: Vec::new(),
        reasoning: None,
        note: None,
    });
    model.finish(StepStatus::Completed, "done");
    chat.update_step(1, model);
    chat.append_answer(" It is noon.");
    chat.finish(None);
    let mut edited = chat.clone();
    assert!(edited.edit_reply(1, "I checked: it is half past twelve."));
    chat.begin("Thanks".into());
    edited.begin("Thanks".into());
    let replayed = |chat: &Chat| {
        let context = chat.context();
        context
            .iter()
            .filter(|m| m.role == Role::Assistant)
            .map(|m| (m.content.clone(), m.replay.is_some()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        replayed(&chat),
        [
            ("Let me check the clock.".to_string(), true),
            (" It is noon.".to_string(), false)
        ]
    );
    assert_eq!(
        replayed(&edited),
        [("I checked: it is half past twelve.".to_string(), false)]
    );
}

#[test]
fn a_long_tool_result_goes_out_again_clipped_as_it_was_sent() {
    use crate::domain::execution::{Step, StepKind, StepStatus};
    use crate::domain::transcript::{RESULT_BYTES, RecordedCall, RecordedTurn};
    let mut chat = Chat::new(1);
    chat.begin("Read the log".into());
    chat.start_trace(1);
    let mut model = Step::new("model:1".into(), StepKind::Model, "Model".into());
    chat.update_step(1, model.clone());
    chat.append_answer("Reading.");
    model.turn = Some(RecordedTurn {
        origin: None,
        text: "Reading.".into(),
        calls: vec![RecordedCall {
            index: 0,
            id: "call-1".into(),
            name: "mcp__logs__read".into(),
            arguments: "{}".into(),
        }],
        output: Vec::new(),
        reasoning: None,
        note: None,
    });
    model.finish(StepStatus::Completed, "done");
    chat.update_step(1, model);
    let mut tool = Step::new("tool:1:0".into(), StepKind::Tool, "read".into());
    tool.result_confirmed = true;
    tool.output = "line\n".repeat(RESULT_BYTES);
    tool.finish(StepStatus::Completed, "done");
    chat.update_step(1, tool);
    chat.append_answer(" It is long.");
    chat.finish(None);
    chat.begin("Thanks".into());
    let context = chat.context();
    let replay = context
        .iter()
        .find_map(|m| m.replay.as_ref())
        .expect("the round goes out again");
    assert!(replay.results[0].len() < RESULT_BYTES + 100);
    assert!(replay.results[0].contains("bytes left out"));
}

#[test]
fn a_reply_the_app_closed_under_is_stopped_and_offered_to_continue() {
    use crate::domain::execution::{Step, StepKind, StepStatus};
    let mut chat = Chat::new(1);
    chat.begin("Refactor the parser".into());
    chat.start_trace(1);
    chat.update_step(
        1,
        Step::new("tool:1:0".into(), StepKind::Tool, "运行命令".into()),
    );
    chat.messages[1].content = "Running the tests first.".into();
    chat.recover_after_close();
    assert_eq!(chat.traces[0].steps[0].status, StepStatus::Stopped);
    assert_eq!(chat.messages[1].content, "Running the tests first.");
    assert!(
        chat.error
            .as_deref()
            .is_some_and(|error| error.contains("interrupted=closed")),
        "{:?}",
        chat.error
    );

    // A chat that had finished, or failed on its own, is left as it was.
    let mut finished = Chat::new(2);
    finished.begin("Hello".into());
    finished.messages[1].content = "Hi.".into();
    finished.finish(None);
    finished.recover_after_close();
    assert!(finished.error.is_none());
    let mut failed = Chat::new(3);
    failed.begin("Hello".into());
    failed.start_trace(2);
    failed.update_step(
        2,
        Step::new("model:2".into(), StepKind::Model, "Model".into()),
    );
    failed.error = Some("HTTP 500".into());
    failed.recover_after_close();
    assert_eq!(failed.error.as_deref(), Some("HTTP 500"));
}

#[test]
fn what_a_damaged_file_holds_that_does_not_fit_the_messages_is_dropped() {
    use crate::domain::{
        CommandInvocation, ReplyVersion, ReplyVersions,
        execution::{Step, StepKind, Trace},
    };
    let mut chat = Chat::new(1);
    for (role, text) in [
        (Role::User, "q1"),
        (Role::Assistant, "a1"),
        (Role::User, "q2"),
        (Role::Assistant, "a2"),
    ] {
        chat.messages.push(Message::text(role, text));
    }
    let kept = |shown| ReplyVersions {
        others: vec![ReplyVersion {
            content: "older".into(),
            ..Default::default()
        }],
        shown,
    };
    // Kept for the first question; one shown far past what is kept; one for a reply,
    // one for a question with no reply after it, one past the end.
    chat.versions.insert(0, kept(1));
    chat.versions.insert(2, kept(usize::MAX));
    chat.versions.insert(1, kept(0));
    chat.versions.insert(usize::MAX, kept(0));
    let trace = |message| Trace {
        message,
        request: 1,
        steps: vec![Step::new(
            "tool:1:0".into(),
            StepKind::Tool,
            "读取文件".into(),
        )],
    };
    chat.traces = vec![trace(3), trace(4), trace(999)];
    let command = CommandInvocation {
        id: "c".into(),
        name: "review".into(),
        prompt: "{{input}}".into(),
    };
    chat.commands.insert(2, command.clone());
    chat.commands.insert(7, command);
    chat.mend();
    assert_eq!(chat.versions.keys().copied().collect::<Vec<_>>(), [0, 2]);
    assert_eq!(chat.versions[&0].shown, 1);
    assert_eq!(
        chat.versions[&2].shown, 1,
        "the reply shown is the last kept"
    );
    assert_eq!(
        chat.traces
            .iter()
            .map(|trace| trace.message)
            .collect::<Vec<_>>(),
        [3]
    );
    assert_eq!(chat.commands.keys().copied().collect::<Vec<_>>(), [2]);
    // A chat that holds nothing out of place is left as it is.
    chat.versions.insert(2, kept(0));
    chat.mend();
    assert_eq!(chat.versions[&2].shown, 0);
}
