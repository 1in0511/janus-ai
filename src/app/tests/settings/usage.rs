use super::super::*;

#[test]
fn usage_counts_each_call_once_across_branches_and_earlier_replies() {
    use crate::domain::{
        Message, ReplyVersion, ReplyVersions, Role,
        execution::{Step, StepKind, Trace, Usage},
    };
    let mut app = app();
    let context = egui::Context::default();
    let mut step = Step::new("model:1".into(), StepKind::Model, "Model".into());
    step.model = Some("m".into());
    step.usage = Some(Usage {
        input: 100,
        output: 10,
        ..Default::default()
    });
    let mut earlier = step.clone();
    earlier.started_at -= 1000;
    let chat = &mut app.state.chats[0];
    chat.messages.push(Message::text(Role::User, "q"));
    chat.messages.push(Message::text(Role::Assistant, "a"));
    chat.traces.push(Trace {
        message: 1,
        request: 1,
        steps: vec![step],
    });
    chat.versions.insert(
        0,
        ReplyVersions {
            others: vec![ReplyVersion {
                content: "an earlier reply".into(),
                reasoning: None,
                steps: vec![earlier],
            }],
            shown: 1,
        },
    );
    let branch = chat.branch(2, 1).unwrap();
    app.state.chats.push(branch);
    // Nothing is worked out while another tab is open.
    assert!(app.data_info(&context).usage.is_empty());
    crate::ui::pages::settings::show_data_tab(&context);
    let usage = app.data_info(&context).usage;
    assert_eq!(usage.len(), 1);
    assert_eq!(usage[0].calls, 2);
    assert_eq!(usage[0].usage.input, 200);

    // A reply being written is not counted again for every piece of its text.
    let (cancel, _cancelled) = oneshot::channel();
    app.active.insert(1, Active::reply(7, cancel));
    app.data_info(&context);
    let counted = app.usage_cache.as_ref().unwrap().0;
    app.state.chats[0].append_answer(" and more");
    app.data_info(&context);
    assert_eq!(app.usage_cache.as_ref().unwrap().0, counted);
    // Once it ends, it is.
    app.stop(1);
    app.data_info(&context);
    assert_ne!(app.usage_cache.as_ref().unwrap().0, counted);
}
