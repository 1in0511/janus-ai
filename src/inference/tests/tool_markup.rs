use super::*;
use crate::domain::execution::StepKind;
use crate::inference::Turn;

const RAW_CALL: &str = "我现在执行。\n<｜DSML｜ calls><｜DSML｜ invoke name=“Bash”><｜DSML｜ parameter name=“command” string=“true”>touch unexpected.txt</｜DSML｜ parameter></｜DSML｜ invoke></｜DSML｜ calls>";

const HERMES_CALL: &str = "我先看看这个文件。\n\n<tool_call>\n{\"name\": \"run_command\", \"arguments\": {\"command\": \"touch unexpected.txt\"}}\n</tool_call>";

#[test]
fn raw_tool_calls_are_an_agent_protocol_error_and_never_execute_as_a_command() {
    for (raw, format, streaming) in [
        (RAW_CALL, "DSML", false),
        (RAW_CALL, "DSML", true),
        (HERMES_CALL, "<tool_call>", false),
        (HERMES_CALL, "<tool_call>", true),
    ] {
        let choice = if streaming {
            json!({"delta":{"content":raw},"finish_reason":"stop"})
        } else {
            json!({"message":{"content":raw},"finish_reason":"stop"})
        };
        let value = json!({"choices":[choice]});
        let body = if streaming {
            format!("data: {value}\n\ndata: [DONE]\n\n")
        } else {
            value.to_string()
        };
        let (mut settings, server) = scripted_service(vec![(
            "200 OK",
            if streaming {
                "text/event-stream"
            } else {
                "application/json"
            },
            &body,
        )]);
        settings.model = "raw-dsml-fixture".into();
        settings.disabled_tool_groups = crate::agent::tools::catalog::groups()
            .iter()
            .map(|(g, _)| g.to_string())
            .collect();

        let root = crate::workspace::fixture();
        let mut steps = Vec::new();
        let mut answer = String::new();
        let error = run_request(crate::agent::run(
            &settings,
            &[Message::text(Role::User, "inspect")],
            &crate::workspace::Workspace::open(&root).unwrap(),
            |text| answer.push_str(&text),
            |step| step.record(&mut steps),
        ))
        .unwrap_err();
        assert!(
            error.contains(format)
                && error.contains("未执行本轮工具")
                && error.contains("--tool-call-parser"),
            "{error}"
        );
        assert!(!root.join("unexpected.txt").exists());
        assert!(!steps.iter().any(|step| step.kind == StepKind::Tool));
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 1);
        let body: Value =
            serde_json::from_str(requests[0].split_once("\r\n\r\n").unwrap().1).unwrap();
        assert!(body.get("tools").is_none());
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn tool_calls_printed_in_each_common_format_are_named() {
    let printed = [
        (
            "<tool_call>\n{\"name\": \"read_file\", \"arguments\": {\"path\": \"a.rs\"}}\n</tool_call>",
            "<tool_call>",
        ),
        (
            "我来看看。\n\n<tool_call>\n<function=read_file>\n<parameter=path>\na.rs\n</parameter>\n</function>\n</tool_call>",
            "<tool_call>",
        ),
        (
            "<tool_call>read_file\n<arg_key>path</arg_key>\n<arg_value>a.rs</arg_value>\n</tool_call>",
            "<tool_call>",
        ),
        (
            "<function=read_file>\n<parameter=path>\na.rs\n</parameter>\n</function>",
            "<function=…>",
        ),
        (
            "[TOOL_CALLS][{\"name\": \"read_file\", \"arguments\": {\"path\": \"a.rs\"}}]",
            "[TOOL_CALLS]",
        ),
        (
            "[TOOL_CALLS]read_file[ARGS]{\"path\": \"a.rs\"}",
            "[TOOL_CALLS]",
        ),
        (
            "<|python_tag|>{\"name\": \"read_file\", \"parameters\": {\"path\": \"a.rs\"}}",
            "<|python_tag|>",
        ),
        (
            "<|python_tag|>brave_search.call(query=\"janus\")",
            "<|python_tag|>",
        ),
        (
            "<｜tool▁calls▁begin｜><｜tool▁call▁begin｜>function<｜tool▁sep｜>read_file\n```json\n{\"path\": \"a.rs\"}\n```<｜tool▁call▁end｜><｜tool▁calls▁end｜>",
            "DeepSeek",
        ),
        (
            "<|tool_calls_section_begin|><|tool_call_begin|>functions.read_file:0<|tool_call_argument_begin|>{\"path\": \"a.rs\"}<|tool_call_end|><|tool_calls_section_end|>",
            "Kimi",
        ),
        (
            "<minimax:tool_call>\n<invoke name=\"read_file\">\n<parameter name=\"path\">a.rs</parameter>\n</invoke>\n</minimax:tool_call>",
            "MiniMax",
        ),
        (
            "<|start|>assistant to=functions.read_file<|channel|>commentary json<|message|>{\"path\": \"a.rs\"}<|call|>",
            "Harmony",
        ),
    ];
    for (text, format) in printed {
        let turn = Turn {
            text: text.into(),
            ..Default::default()
        };
        let Err(error) = turn.validate_tool_text() else {
            panic!("not refused: {text}");
        };
        assert!(error.contains(format), "{text}: {error}");
    }

    // Writing about the formats is a reply: in code, quoted, or naming a token
    // without a call after it.
    let replies = [
        "Qwen wraps each call in `<tool_call>` tags.",
        "The <tool_call> tag wraps a JSON object.",
        "Mistral starts calls with [TOOL_CALLS] and Llama with <|python_tag|>.",
        "```xml\n<tool_call>\n{\"name\": \"read_file\"}\n</tool_call>\n```",
        "> <tool_call>\n> {\"name\": \"read_file\"}\n> </tool_call>",
        "Use <function=name> to start one.",
    ];
    for text in replies {
        let turn = Turn {
            text: text.into(),
            ..Default::default()
        };
        assert!(turn.validate_tool_text().is_ok(), "{text}");
    }
}
