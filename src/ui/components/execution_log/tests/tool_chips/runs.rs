use super::*;

fn long_run(count: usize) -> Trace {
    trace(
        (0..count)
            .map(|index| {
                let path = format!("file{index}.rs");
                let mut step = tool(
                    &format!("read-{index}"),
                    &format!("读取文件 · {path}"),
                    serde_json::json!({ "path": path }),
                    serde_json::json!({"content":"fn main() {}"}),
                );
                step.started_at = step.finished_at.unwrap();
                step
            })
            .collect(),
    )
}

fn settle(context: &egui::Context, trace: &Trace, latest: bool) -> egui::FullOutput {
    for _ in 0..30 {
        frame_in(context, trace, latest, vec![]);
    }
    frame_in(context, trace, latest, vec![])
}

#[test]
fn a_long_run_shows_its_latest_steps_and_the_earlier_ones_when_asked() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    // A few more than stay in view are no reason for a line that says so.
    let output = settle(&context, &long_run(11), true);
    assert!(contains(&output, "file0.rs"));
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    let trace = long_run(20);
    let output = settle(&context, &trace, true);
    assert!(contains(&output, "20 次工具调用"));
    assert!(contains(&output, "file12.rs") && contains(&output, "file19.rs"));
    assert!(!contains(&output, "file11.rs"));
    frame(&context, &trace, click_tag(&output, "前面还有 12 步"));
    let output = settle(&context, &trace, true);
    assert!(contains(&output, "file0.rs") && !contains(&output, "前面还有"));
}

#[test]
fn a_run_of_an_earlier_reply_is_one_line_until_it_is_opened() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    let mut trace = long_run(20);
    trace.steps.push(fixture().steps.pop().unwrap());
    settle(&context, &trace, true);
    // The next message is sent: at once, not before the eyes of whoever scrolls back.
    let output = frame_in(&context, &trace, false, vec![]);
    assert!(contains(&output, "21 次工具调用"));
    assert!(!contains(&output, "file19.rs"));
    // What it changed stays in view.
    assert!(contains(&output, "page.html"));
    let events = click_tag(&output, "21 次工具调用");
    frame_in(&context, &trace, false, events);
    let output = settle(&context, &trace, false);
    assert!(contains(&output, "file0.rs") && contains(&output, "file19.rs"));
    // A run the reader opened or closed stays so.
    let output = settle(&context, &trace, true);
    assert!(contains(&output, "file0.rs"));
    // A single call says as much as a line over it would.
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    for latest in [true, false] {
        let output = settle(&context, &long_run(1), latest);
        assert!(contains(&output, "file0.rs") && !contains(&output, "工具调用"));
    }
}

#[test]
fn a_row_ends_with_what_came_of_its_step() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    let mut trace = fixture();
    let display = |label: &str, chip: &str, note: &str| crate::domain::tool::ToolDisplay {
        icon: Default::default(),
        label: label.into(),
        chip: chip.into(),
        mono: true,
        note: note.into(),
    };
    let mut read = long_run(1).steps.remove(0);
    read.display = Some(display("读取文件", "file0.rs", "共 42 行"));
    let mut failed = tool(
        "test",
        "执行命令 · cargo test",
        serde_json::json!({"command":"cargo test"}),
        serde_json::json!({"error":"退出码：101\nmore"}),
    );
    failed.display = Some(display("执行命令", "cargo test", ""));
    failed.finish(StepStatus::Failed, "退出码：101\nmore");
    failed.started_at = failed.finished_at.unwrap() - 125_000;
    trace.steps.extend([read, failed]);
    let output = settle(&context, &trace, true);
    for note in ["+1−1", "共 42 行", "退出码：1012 分 5 秒"] {
        point(&output, note);
    }
    // A long command leaves room for them.
    trace.steps[3].display.as_mut().unwrap().chip = "x".repeat(400);
    let output = settle(&context, &trace, true);
    let note = point(&output, "退出码：1012 分 5 秒");
    assert!(note.x < 900. && note.x > 500., "{note:?}");
}

#[test]
fn a_file_that_moved_counts_only_the_lines_that_changed_on_the_way() {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    let change = |path: &str, before: Option<&str>, after: &str| FileChange {
        path: path.into(),
        before: before.map(str::to_owned),
        after: after.into(),
    };
    let text = "one\ntwo\nthree\n";
    let mut moved = tool(
        "move",
        "移动路径 · a.txt",
        serde_json::json!({"source":"a.txt","destination":"b.txt"}),
        serde_json::json!({"moved":true}),
    );
    moved.display = Some(crate::domain::tool::ToolDisplay {
        icon: Default::default(),
        label: "移动路径".into(),
        chip: "a.txt".into(),
        mono: true,
        note: "已移动".into(),
    });
    moved.change = Some(change("a.txt", Some(text), ""));
    moved.changes = vec![change("b.txt", None, text)];
    let output = settle(&context, &trace(vec![moved.clone()]), true);
    assert!(contains(&output, "已移动") && !contains(&output, "+3−3"));
    let changed = change("b.txt", Some(text), "one\n2\ntwo and a half\nthree\n");
    moved.changes.push(changed);
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    let output = settle(&context, &trace(vec![moved]), true);
    point(&output, "+2−1");
}
