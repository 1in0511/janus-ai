use super::*;

#[test]
fn run_and_rows_collapse_independently_and_show_real_command_output() {
    let context = egui::Context::default();
    let mut trace = fixture();
    let initial = advance(&context, &trace, 24);
    assert!(contains(&initial, "2 次工具调用，0 次模型响应"));
    assert!(contains(&initial, "cargo check"));
    assert!(!contains(&initial, "checks passed"));
    frame(&context, &trace, click_tag(&initial, "执行命令"));
    let expanded = advance(&context, &trace, 24);
    assert!(contains(&expanded, "checks passed"));
    assert!(!contains(&expanded, "<h1>New</h1>"));
    frame(
        &context,
        &trace,
        click_tag(&expanded, "2 次工具调用，0 次模型响应"),
    );
    let closed = advance(&context, &trace, 24);
    assert!(!contains(&closed, "cargo check"));
    trace.steps.push(tool(
        "read",
        "读取文件 · main.rs",
        serde_json::json!({"path":"main.rs"}),
        serde_json::json!({"content":"fn main() {}"}),
    ));
    let changed = advance(&context, &trace, 24);
    assert!(contains(&changed, "3 次工具调用，0 次模型响应"));
    assert!(!contains(&changed, "main.rs"));
    frame(
        &context,
        &trace,
        click_tag(&changed, "3 次工具调用，0 次模型响应"),
    );
    let reopened = advance(&context, &trace, 24);
    assert!(contains(&reopened, "checks passed"));
    assert!(contains(&reopened, "main.rs"));
}

#[test]
fn duplicate_operation_labels_have_separate_disclosure_state() {
    let context = egui::Context::default();
    let trace = trace(vec![
        tool(
            "a",
            "读取文件 · a.txt",
            serde_json::json!({"path":"a.txt"}),
            serde_json::json!({"content":"first contents"}),
        ),
        tool(
            "b",
            "读取文件 · b.txt",
            serde_json::json!({"path":"b.txt"}),
            serde_json::json!({"content":"second contents"}),
        ),
    ]);
    let initial = advance(&context, &trace, 24);
    frame(&context, &trace, click(point(&initial, "b.txt")));
    let expanded = advance(&context, &trace, 24);
    assert!(contains(&expanded, "second contents"));
    assert!(!contains(&expanded, "first contents"));
}

#[test]
fn failed_tools_keep_the_error_visible_and_reverted_files_have_no_net_diff_chip() {
    let mut trace = fixture();
    trace.steps[0].finish(StepStatus::Failed, "命令退出码：1");
    trace.steps[0].output =
        serde_json::json!({"stdout":"","stderr":"build failed","exit_code":1}).to_string();
    let mut revert = trace.steps[1].clone();
    revert.id = "revert".into();
    let change = revert.change.as_mut().unwrap();
    change.before = Some(change.after.clone());
    change.after = "<h1>Old</h1>\n".into();
    trace.steps.push(revert);
    assert!(files::collect(&trace.steps).is_empty());
    let context = egui::Context::default();
    let output = advance(&context, &trace, 24);
    assert!(contains(&output, "1 项失败"));
    frame(&context, &trace, click_tag(&output, "执行命令"));
    assert!(contains(&advance(&context, &trace, 24), "build failed"));
}
