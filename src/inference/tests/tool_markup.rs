use super::*;
use crate::domain::execution::StepKind;

const RAW_CALL: &str = "我现在执行。\n<｜DSML｜ calls><｜DSML｜ invoke name=“Bash”><｜DSML｜ parameter name=“command” string=“true”>touch unexpected.txt</｜DSML｜ parameter></｜DSML｜ invoke></｜DSML｜ calls>";

#[test]
fn raw_dsml_is_an_agent_protocol_error_and_never_executes_as_a_command() {
    for streaming in [false, true] {
        let choice = if streaming {
            json!({"delta":{"content":RAW_CALL},"finish_reason":"stop"})
        } else {
            json!({"message":{"content":RAW_CALL},"finish_reason":"stop"})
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
            error.contains("DSML") && error.contains("未执行本轮工具"),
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
