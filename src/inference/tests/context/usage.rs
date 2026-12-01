use super::*;
use crate::domain::context::{ContextUsage, UsageSource};

fn snapshots(settings: Settings, messages: Vec<Message>) -> Vec<ContextUsage> {
    let (sender, receiver) = mpsc::channel();
    let _cancel = spawn_chat(
        settings,
        messages,
        None,
        11,
        17,
        Arc::new(move |event| {
            sender.send(event).unwrap();
        }),
    );
    let mut snapshots = Vec::new();
    loop {
        match receiver.recv_timeout(Duration::from_secs(5)).unwrap() {
            Event::ContextUsage {
                chat,
                request,
                usage,
            } => {
                assert_eq!((chat, request), (11, 17));
                snapshots.push(usage);
            }
            Event::Finished { error, .. } => {
                assert!(error.is_none(), "{error:?}");
                return snapshots;
            }
            _ => {}
        }
    }
}

#[test]
fn usage_is_calibrated_by_responses_without_extra_counting_requests() {
    for (usage, source, expected) in [
        (
            json!({"prompt_tokens":1200,"completion_tokens":50}),
            UsageSource::Reported,
            Some(1250),
        ),
        (json!({"prompt_tokens":1200}), UsageSource::Calibrated, None),
        (Value::Null, UsageSource::Estimated, None),
    ] {
        let response =
            json!({"choices":[{"message":{"content":"这是一个完整回复"}}],"usage":usage})
                .to_string();
        let (mut settings, server) =
            scripted_service(vec![("200 OK", "application/json", &response)]);
        settings.model = "usage-ring-fixture".into();
        let values = snapshots(
            settings.clone(),
            vec![Message {
                replay: None,
                attachments: Vec::new(),
                role: Role::User,
                content: "Hello".into(),
                reasoning_content: None,
            }],
        );
        assert_eq!(server.join().unwrap().len(), 1);
        assert_eq!(values[0].source, UsageSource::Estimated);
        let last = values.last().unwrap();
        assert_eq!(last.source, source);
        assert!(last.matches(&settings));
        if let Some(expected) = expected {
            assert_eq!(last.tokens, expected);
        } else {
            assert!(last.tokens > values[0].tokens);
        }
    }
}
