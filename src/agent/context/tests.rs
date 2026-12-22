use super::*;
use serde_json::json;
#[test]
fn binary_attachments_are_not_estimated_as_base64_text_tokens() {
    let encoded = "A".repeat(1_000_000);
    for value in [
        json!({"messages":[{"content":[{"type":"image_url","image_url":{"url":format!("data:image/png;base64,{encoded}")}}]}]}),
        json!({"contents":[{"parts":[{"inlineData":{"mimeType":"image/png","data":encoded}}]}]}),
        json!({"messages":[{"images":[encoded]}]}),
    ] {
        let size = budget::request_size(&value);
        assert!(size.tokens < 5000, "{}", size.tokens);
        assert!(size.bytes > 1_000_000);
    }
}

#[test]
fn a_pdf_is_estimated_by_its_pages_not_its_size() {
    use base64::Engine;
    let pdf = |pages: usize| {
        let mut file = String::from("%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n");
        let kids: Vec<String> = (0..pages).map(|n| format!("{} 0 R", n + 3)).collect();
        file.push_str(&format!(
            "2 0 obj << /Type /Pages /Kids [{}] /Count {pages} >> endobj\n",
            kids.join(" ")
        ));
        for n in 0..pages {
            file.push_str(&format!(
                "{} 0 obj << /Type /Page /Parent 2 0 R >> endobj\n",
                n + 3
            ));
        }
        file.push_str("trailer << /Root 1 0 R >>\n%%EOF\n");
        base64::engine::general_purpose::STANDARD.encode(file)
    };
    let tokens = |encoded: String| {
        budget::request_size(&json!({"messages":[{"content":[{"type":"file","file":{"file_data":format!("data:application/pdf;base64,{encoded}")}}]}]})).tokens
    };
    let short = tokens(pdf(2));
    let long = tokens(pdf(80));
    assert!((4_000..6_000).contains(&short), "{short}");
    assert!(long >= 190_000, "80 pages are a book's worth: {long}");
}

#[test]
fn a_message_marked_for_the_cache_is_no_larger() {
    let mut body = json!({"messages":[{"role":"user","content":"Add tests."}]});
    let plain = budget::request_size(&body);
    body["messages"][0][crate::inference::CACHE_POINT] = json!(true);
    let marked = budget::request_size(&body);
    assert_eq!((marked.tokens, marked.bytes), (plain.tokens, plain.bytes));
}

#[test]
fn folding_is_planned_with_what_the_service_charges_for_its_cache() {
    use crate::domain::{
        model::{ContextSource, ModelContext, Price},
        settings::Provider,
    };
    let planned = |provider: Provider, base_url: &str, model: &str, price: Option<Price>| {
        let mut settings = Settings::default();
        settings.connection.provider = provider;
        settings.connection.base_url = base_url.into();
        settings.connection.model = model.into();
        let mut context = ModelContext::new(200_000, None, ContextSource::Service).unwrap();
        context.price = price;
        settings.model_contexts.insert(model.into(), context);
        let price = cache(&settings).price;
        (price.read, price.write)
    };
    let listed = |cache_read, cache_write| {
        Some(Price {
            input: 4.,
            output: 20.,
            cache_read,
            cache_write,
            ..Default::default()
        })
    };
    let other = "https://fixture.example/v1";
    assert_eq!(
        planned(
            Provider::OpenAi,
            other,
            "fixture",
            listed(Some(0.2), Some(6.))
        ),
        (50, 1500)
    );
    // Where no list says it, what is known of the service.
    let claude = "claude-opus-5-6";
    let anthropic = Provider::Anthropic.base_url();
    for (price, expected) in [
        (None, (100, 1250)),
        (listed(None, None), (100, 1250)),
        (listed(Some(0.2), None), (50, 1250)),
    ] {
        assert_eq!(
            planned(Provider::Anthropic, anthropic, claude, price),
            expected
        );
    }
    let openai = "openai/gpt-5.6-sol";
    assert_eq!(planned(Provider::OpenAi, other, openai, None), (100, 1250));
    // Another vendor that speaks Anthropic's protocol caches as it does on its own.
    let gateway = "https://fixture.example/anthropic";
    assert_eq!(
        planned(Provider::OpenAi, gateway, "glm-5.3", None),
        (100, 1000)
    );
    assert_eq!(
        planned(Provider::OpenAi, other, "fixture", None),
        (100, 1000)
    );
}

#[test]
fn the_workspace_frame_carries_no_redundant_framing_and_no_empty_headings() {
    use crate::domain::{Message, Role, Settings};
    let root = tempfile::tempdir().unwrap();
    let workspace = crate::workspace::Workspace::open(root.path()).unwrap();
    let settings = Settings::default();
    let goal = [Message::text(Role::User, "count the lines of a.txt")];

    let framed = prepare::messages(&settings, &goal, Some(&workspace), None).unwrap();
    let system = framed
        .iter()
        .find(|m| m.role == Role::System)
        .expect("a workspace frame always carries a system message");

    // Tool availability travels in the request's own tool list, so restating it (or
    // the sandbox rules) in the system frame only adds tokens to every round.
    for redundant in [
        "Only tools explicitly supplied",
        "historical tool calls",
        "Only report work supported by execution evidence",
        "Ask the user for required input",
        "OS filesystem sandbox",
        "private temporary home",
        "Never claim a command",
    ] {
        assert!(
            !system.content.contains(redundant),
            "redundant framing is back in the workspace frame: {redundant:?}"
        );
    }
    // Still required: the sandbox genuinely sees a different path than tool arguments.
    #[cfg(target_os = "windows")]
    assert!(system.content.contains("/workspace"));
    assert!(system.content.contains("Answer in the user's language"));
    assert!(system.content.contains("relative to this workspace"));
    // Nothing sits under either heading here, so neither should be spent.
    assert!(
        !system.content.contains("User preferences:"),
        "{}",
        system.content
    );
    assert!(
        !system.content.contains("Project instructions:"),
        "{}",
        system.content
    );

    // When there is something to say, the heading comes back with it.
    let configured = Settings {
        instructions: "always answer in Japanese".into(),
        ..Default::default()
    };
    let framed = prepare::messages(&configured, &goal, Some(&workspace), None).unwrap();
    let system = framed.iter().find(|m| m.role == Role::System).unwrap();
    assert!(
        system
            .content
            .contains("User preferences:\nalways answer in Japanese")
    );
    assert!(!system.content.contains("Project instructions:"));

    std::fs::write(root.path().join("AGENTS.md"), "run the formatter first").unwrap();
    let framed = prepare::messages(&settings, &goal, Some(&workspace), None).unwrap();
    let system = framed.iter().find(|m| m.role == Role::System).unwrap();
    assert!(system.content.contains("Project instructions:"));
    assert!(system.content.contains("run the formatter first"));
    assert!(!system.content.contains("User preferences:"));
}

#[test]
fn a_plain_history_longer_than_the_window_keeps_its_first_and_newest_exchanges() {
    use crate::domain::{Message, Role, Settings};
    let settings = Settings {
        connection: crate::domain::settings::ModelService {
            context_window_tokens: 4096,
            ..Default::default()
        },
        ..Default::default()
    };
    let filler = "word ".repeat(300);
    let mut messages = vec![Message::text(Role::System, "be brief")];
    messages.push(Message::text(Role::User, "RULE: answer in French"));
    messages.push(Message::text(Role::Assistant, "D'accord"));
    for i in 0..30 {
        messages.push(Message::text(Role::User, format!("question {i} {filler}")));
        messages.push(Message::text(
            Role::Assistant,
            format!("answer {i} {filler}"),
        ));
    }
    messages.push(Message::text(Role::User, "CURRENT"));
    // A history that fits is sent whole and unchanged.
    let short = messages[..3].to_vec();
    assert_eq!(fit(&settings, short.clone(), None).len(), short.len());

    let fitted = fit(&settings, messages.clone(), None);
    assert!(frame(&settings, &fitted, 1.0).is_ok());
    assert!(frame(&settings, &messages, 1.0).is_err());
    assert_eq!(fitted[1].content, "RULE: answer in French");
    assert_eq!(fitted[2].content, "D'accord");
    assert_eq!(fitted.last().unwrap().content, "CURRENT");
    // The newest exchanges come right before the current request, whole and in order.
    let n = fitted.len();
    assert!(fitted[n - 2].content.starts_with("answer 29"));
    assert!(fitted[n - 3].content.starts_with("question 29"));
    assert_eq!(fitted[3].role, Role::User);
    // The system text stays as it was; the gap is named where it is.
    assert_eq!(fitted[0].content, "be brief");
    let omitted = messages.len() - fitted.len();
    let note = format!(
        "[Note from the app, not the user: {omitted} earlier messages of this conversation are \
         not included here, because it has grown longer than the model's context window.]\n\nquestion "
    );
    assert!(
        fitted[3].content.starts_with(&note),
        "{}",
        fitted[3].content
    );
}

#[test]
fn a_chat_over_its_window_mostly_adds_to_what_it_sent_before() {
    use crate::domain::{Message, Role, Settings};
    let settings = Settings {
        connection: crate::domain::settings::ModelService {
            base_url: "https://growing.test/v1".into(),
            context_window_tokens: 16_384,
            ..Default::default()
        },
        ..Default::default()
    };
    let limit = input_limit(&settings);
    let mut messages = vec![
        Message::text(Role::System, "be brief"),
        Message::text(Role::User, "RULE: answer in French"),
        Message::text(Role::Assistant, "D'accord"),
    ];
    let (mut last, mut kept, mut steps, mut fullest) = (Vec::new(), 0, 0, 0);
    for i in 0..240 {
        let text = |role: &str| format!("{role} {i} {}", "word ".repeat(50 + i * 37 % 200));
        messages.push(Message::text(Role::User, text("question")));
        let sent = fit(&settings, messages.clone(), None);
        let size = body_tokens(&inference::request_body(&settings, &sent));
        assert!(size <= limit, "{size} of {limit}");
        fullest = fullest.max(size);
        // The service counts now a little more, now a little less than estimated.
        budget::calibrate(&settings, size, size * (97 + i % 7) / 100);
        assert_eq!(sent.last().unwrap().content, text("question"));
        let texts: Vec<String> = sent.iter().map(|m| m.content.clone()).collect();
        assert_eq!(
            texts[..3],
            ["be brief", "RULE: answer in French", "D'accord"]
        );
        if !last.is_empty() {
            steps += 1;
            kept += usize::from(texts.starts_with(&last));
        }
        last = texts;
        messages.push(Message::text(Role::Assistant, text("answer")));
    }
    assert!(kept * 5 >= steps * 4, "{kept} of {steps}");
    // Little of the window is given up for it.
    assert!(fullest > limit * 9 / 10, "{fullest} of {limit}");
}

#[test]
fn the_room_kept_for_results_gives_way_before_the_request_fails() {
    use crate::domain::{Message, Role, Settings};
    let settings = Settings {
        connection: crate::domain::settings::ModelService {
            context_window_tokens: 8192,
            ..Default::default()
        },
        ..Default::default()
    };
    let limit = input_limit(&settings);
    let filler = "word ".repeat(200);
    let mut messages = vec![Message::text(Role::System, "be brief")];
    for i in 0..20 {
        messages.push(Message::text(Role::User, format!("question {i} {filler}")));
        messages.push(Message::text(
            Role::Assistant,
            format!("answer {i} {filler}"),
        ));
    }
    messages.push(Message::text(Role::User, "CURRENT"));
    // A tool list that leaves less room than the reserve, but room for the request.
    let current = request_size(&inference::request_body(&settings, &messages[..1])).tokens + 40;
    let mut description = String::new();
    let tools = loop {
        let tools = json!([{"type":"function","function":{"name":"t","description":description}}]);
        let mut body = inference::request_body(&settings, &[messages[0].clone()]);
        body["tools"] = tools.clone();
        if request_size(&body).tokens + current > limit - limit / 8 + 100 {
            break tools;
        }
        description.push_str(&"word ".repeat(50));
    };
    let fitted = fit(&settings, messages.clone(), Some(&tools));
    assert!(fitted.len() < messages.len());
    assert!(fitted.last().unwrap().content.ends_with("\n\nCURRENT"));
    let mut body = inference::request_body(&settings, &fitted);
    body["tools"] = tools;
    assert!(validate_packet(&body, limit, 1.0).is_ok());
}

#[test]
fn a_model_that_counts_fewer_tokens_than_estimated_gets_more_of_its_window() {
    use crate::domain::{Message, Role, Settings};
    let settings = Settings {
        connection: crate::domain::settings::ModelService {
            base_url: "https://calibration.test/v1".into(),
            model: "counts-chinese-cheaply".into(),
            context_window_tokens: 16_384,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut other = settings.clone();
    other.connection.model = "another".into();
    let filler = "这是一段用来占位的中文。".repeat(40);
    let mut messages = vec![Message::text(Role::System, "be brief")];
    for i in 0..30 {
        messages.push(Message::text(Role::User, format!("问题 {i} {filler}")));
        messages.push(Message::text(Role::Assistant, format!("回答 {i} {filler}")));
    }
    messages.push(Message::text(Role::User, "CURRENT"));
    let before = fit(&settings, messages.clone(), None).len();
    assert!(before < messages.len());
    let (_, estimate) = frame(&settings, &fit(&settings, messages.clone(), None), 1.0).unwrap();

    // Small requests say nothing; a model counting half the estimate gets nearly twice
    // the room, a tenth less than seen.
    budget::calibrate(&settings, 500, 100);
    assert_eq!(calibration(&settings), 1.0);
    budget::calibrate(&settings, estimate, estimate / 2);
    let known = calibration(&settings);
    assert!((known - 1.8).abs() < 0.01);
    // A sample close to it moves nothing.
    budget::calibrate(&settings, estimate, estimate * 100 / 197);
    assert_eq!(calibration(&settings), known);
    let after = fit(&settings, messages.clone(), None);
    assert!(after.len() > before, "{} > {before}", after.len());
    assert!(frame(&settings, &after, calibration(&settings)).is_ok());
    // Another model on the same service is untouched.
    assert_eq!(calibration(&other), 1.0);

    // One counting more than estimated shrinks it, at most to half.
    budget::calibrate(&settings, estimate, estimate * 5);
    assert_eq!(calibration(&settings), 0.5);
    assert!(fit(&settings, messages.clone(), None).len() < before);
}

#[test]
fn the_room_kept_for_the_answer_is_what_the_request_asks_for() {
    use crate::domain::{
        Settings,
        settings::{ModelService, Provider, ReasoningEffort},
    };
    let service = |provider, model: &str, window| {
        let mut settings = Settings {
            connection: ModelService {
                provider,
                model: model.into(),
                context_window_tokens: window,
                ..Default::default()
            },
            ..Default::default()
        };
        settings
            .reasoning
            .insert(model.into(), ReasoningEffort::High);
        settings
    };
    // Claude thinking adaptively is sent max_tokens 32,000, and the service refuses
    // input that leaves less than that.
    let claude = service(Provider::Anthropic, "claude-opus-5", 200_000);
    assert_eq!(input_limit(&claude), 200_000 - 32_000);
    let mut limited = claude;
    limited.max_output_tokens = Some(6000);
    assert_eq!(input_limit(&limited), 200_000 - 6000);
    // Others keep the usual reserve.
    let other = service(Provider::OpenAi, "gpt-4o", 128_000);
    assert_eq!(input_limit(&other), 128_000 - 8192);
}
