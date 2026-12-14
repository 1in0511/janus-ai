use super::*;
use crate::domain::execution::{Step, StepKind};

/// A chat whose last exchange asked `question` and got `answer` from `model`.
fn answered(chat: &mut Chat, request: u64, question: &str, answer: &str, model: &str) {
    chat.begin(question.into());
    reply(chat, request, answer, model);
}

fn reply(chat: &mut Chat, request: u64, answer: &str, model: &str) {
    chat.start_trace(request);
    let mut step = Step::new(format!("model-{request}"), StepKind::Model, "Model".into());
    step.model = Some(model.into());
    chat.update_step(request, step);
    chat.append_answer(answer);
    let last = chat.messages.len() - 1;
    chat.messages[last].reasoning_content = Some(format!("thinking for {answer}"));
}

fn regenerate(chat: &mut Chat, request: u64, answer: &str, model: &str) {
    let position = chat.messages.len() - 2;
    let content = chat.messages[position].content.clone();
    chat.restart_from(position, &content).unwrap();
    reply(chat, request, answer, model);
}

fn shown(chat: &Chat) -> (&str, Option<&str>, Option<&str>) {
    let reply = chat.messages.last().unwrap();
    let model = chat
        .traces
        .iter()
        .filter(|trace| trace.message == chat.messages.len() - 1)
        .flat_map(|trace| &trace.steps)
        .find_map(|step| step.model.as_deref());
    (
        reply.content.as_str(),
        reply.reasoning_content.as_deref(),
        model,
    )
}

#[test]
fn a_regenerated_reply_keeps_the_earlier_ones_to_go_back_to() {
    let mut chat = Chat::new(1);
    answered(&mut chat, 1, "Tell me a story", "First story", "model-a");
    regenerate(&mut chat, 2, "Second story", "model-b");
    regenerate(&mut chat, 3, "Third story", "model-c");
    assert_eq!(chat.messages.len(), 2);
    let versions = &chat.versions[&0];
    assert_eq!((versions.shown, versions.count()), (2, 3));
    assert_eq!(shown(&chat).0, "Third story");

    assert!(chat.show_reply(0, 0));
    assert_eq!(
        shown(&chat),
        (
            "First story",
            Some("thinking for First story"),
            Some("model-a")
        )
    );
    assert_eq!(chat.versions[&0].shown, 0);
    assert!(chat.show_reply(0, 1));
    assert_eq!(shown(&chat).0, "Second story");
    assert!(chat.show_reply(0, 2));
    assert_eq!(
        shown(&chat),
        (
            "Third story",
            Some("thinking for Third story"),
            Some("model-c")
        )
    );
    assert!(!chat.show_reply(0, 2) && !chat.show_reply(0, 3) && !chat.show_reply(2, 0));
    assert_eq!(chat.traces.len(), 1);

    // The next request reads the reply shown.
    chat.show_reply(0, 0);
    let context = chat.begin("And then?".into());
    assert!(
        context
            .iter()
            .any(|message| message.content == "First story")
    );
    assert!(
        !context
            .iter()
            .any(|message| message.content == "Third story")
    );
}

#[test]
fn a_new_reply_after_going_back_comes_last_and_the_one_shown_keeps_its_place() {
    let mut chat = Chat::new(1);
    answered(&mut chat, 1, "Q", "A", "m");
    regenerate(&mut chat, 2, "B", "m");
    chat.show_reply(0, 0);
    regenerate(&mut chat, 3, "C", "m");
    let order: Vec<_> = (0..3)
        .map(|index| {
            chat.show_reply(0, index);
            chat.messages[1].content.clone()
        })
        .collect();
    assert_eq!(order, ["A", "B", "C"]);
}

#[test]
fn only_the_last_unchanged_exchange_of_a_chat_without_a_workspace_keeps_replies() {
    // An edited message asks something else.
    let mut chat = Chat::new(1);
    answered(&mut chat, 1, "Q", "A", "m");
    regenerate(&mut chat, 2, "B", "m");
    chat.restart_from(0, "Another question").unwrap();
    assert!(chat.versions.is_empty());

    // Going back to an earlier exchange drops what came after.
    let mut chat = Chat::new(1);
    answered(&mut chat, 1, "Q1", "A1", "m");
    answered(&mut chat, 2, "Q2", "A2", "m");
    regenerate(&mut chat, 3, "B2", "m");
    chat.restart_from(0, "Q1").unwrap();
    assert!(chat.versions.is_empty());

    // A workspace reply's file changes cannot be swapped back.
    let mut chat = Chat::new(1);
    chat.workspace = Some("/tmp/project".into());
    answered(&mut chat, 1, "Q", "A", "m");
    regenerate(&mut chat, 2, "B", "m");
    assert!(chat.versions.is_empty());
}

#[test]
fn a_failed_regeneration_loses_none_of_the_earlier_replies() {
    let mut chat = Chat::new(1);
    answered(&mut chat, 1, "Q", "A", "m");
    chat.restart_from(0, "Q").unwrap();
    // It failed before saying anything; the empty reply is not kept.
    chat.start_trace(2);
    chat.finish(Some("HTTP 500".into()));
    // Retrying goes from the message again, whether or not the empty reply stayed.
    chat.restart_from(0, "Q").unwrap();
    reply(&mut chat, 3, "B", "m");
    let versions = &chat.versions[&0];
    assert_eq!((versions.shown, versions.count()), (1, 2));
    chat.show_reply(0, 0);
    assert_eq!(chat.messages[1].content, "A");
}

#[test]
fn at_most_ten_replies_are_kept_dropping_the_oldest() {
    let mut chat = Chat::new(1);
    answered(&mut chat, 1, "Q", "reply 1", "m");
    for request in 2..=12 {
        regenerate(&mut chat, request, &format!("reply {request}"), "m");
    }
    assert_eq!(chat.versions[&0].count(), 10);
    chat.show_reply(0, 0);
    assert_eq!(chat.messages[1].content, "reply 3");
}

#[test]
fn at_the_limit_the_reply_gone_back_to_is_kept_and_the_next_oldest_goes() {
    let mut chat = Chat::new(1);
    answered(&mut chat, 1, "Q", "reply 1", "m");
    for request in 2..=10 {
        regenerate(&mut chat, request, &format!("reply {request}"), "m");
    }
    // The first reply was the one the user liked; trimming used to drop exactly it.
    chat.show_reply(0, 0);
    regenerate(&mut chat, 11, "reply 11", "m");
    let replies: Vec<_> = (0..chat.versions[&0].count())
        .map(|index| {
            chat.show_reply(0, index);
            chat.messages[1].content.clone()
        })
        .collect();
    assert_eq!(replies.len(), 10);
    assert_eq!(replies[0], "reply 1");
    assert!(!replies.contains(&"reply 2".to_owned()), "{replies:?}");
    assert_eq!(replies[9], "reply 11");
}

#[test]
fn an_edit_says_how_many_kept_replies_it_would_drop() {
    let mut chat = Chat::new(1);
    answered(&mut chat, 1, "Q", "A", "m");
    assert_eq!(chat.replies_dropped(0, "Another question"), 0);
    regenerate(&mut chat, 2, "B", "m");
    regenerate(&mut chat, 3, "C", "m");
    assert_eq!(chat.replies_dropped(0, "Q"), 0);
    assert_eq!(chat.replies_dropped(0, " Q \n"), 0);
    assert_eq!(chat.replies_dropped(0, "Another question"), 3);
}

#[test]
fn a_branch_takes_the_earlier_replies_only_with_the_reply() {
    let mut chat = Chat::new(1);
    answered(&mut chat, 1, "Q", "A", "m");
    regenerate(&mut chat, 2, "B", "m");
    assert_eq!(chat.branch(2, 1).unwrap().versions[&0].count(), 2);
    assert!(chat.branch(3, 0).unwrap().versions.is_empty());
}

#[test]
fn a_regeneration_that_ends_before_its_first_step_puts_the_earlier_reply_back() {
    let mut chat = Chat::new(1);
    answered(&mut chat, 1, "Q", "A", "model-a");
    regenerate(&mut chat, 2, "B", "model-b");
    // Stopped, or failed, before the model said or did anything.
    chat.restart_from(0, "Q").unwrap();
    chat.start_trace(3);
    chat.finish(None);
    assert_eq!(chat.messages.len(), 2);
    assert_eq!(shown(&chat), ("B", Some("thinking for B"), Some("model-b")));
    let versions = &chat.versions[&0];
    assert_eq!((versions.shown, versions.count()), (1, 2));
    // The chat goes on with the reply in place, and the older one stays reachable.
    chat.begin("Next".into());
    assert!(chat.context().iter().any(|message| message.content == "B"));
    assert!(chat.versions.contains_key(&0));

    // The only earlier reply comes back with no versions left to switch between.
    let mut single = Chat::new(2);
    answered(&mut single, 1, "Q", "A", "model-a");
    single.restart_from(0, "Q").unwrap();
    single.start_trace(2);
    single.finish(Some("HTTP 500".into()));
    assert_eq!(shown(&single).0, "A");
    assert!(single.versions.is_empty());
    assert_eq!(single.error.as_deref(), Some("HTTP 500"));
}

#[test]
fn a_late_step_of_a_stopped_reply_does_not_land_in_the_one_switched_to() {
    let mut chat = Chat::new(1);
    answered(&mut chat, 1, "Q", "A", "model-a");
    regenerate(&mut chat, 2, "B", "model-b");
    let mut running = Step::new("tool:1:0".into(), StepKind::Tool, "Search".into());
    running.status = crate::domain::execution::StepStatus::Running;
    chat.update_step(2, running.clone());
    chat.finish(None);
    chat.error = Some("cut off".into());
    assert!(chat.show_reply(0, 0));
    assert_eq!(shown(&chat).0, "A");
    assert!(
        chat.error.is_none(),
        "the newest reply's error is not about this one"
    );
    let before = chat.traces.clone();
    let mut finished = running;
    finished.status = crate::domain::execution::StepStatus::Completed;
    finished.output = "late result".into();
    chat.update_step(2, finished);
    assert_eq!(
        serde_json::to_string(&chat.traces).unwrap(),
        serde_json::to_string(&before).unwrap(),
        "the late result went nowhere"
    );
}
