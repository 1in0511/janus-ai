use super::*;
use crate::ui::theme;

#[test]
fn running_install_shows_live_output_without_opening_the_details_and_bounds_the_tail() {
    let context = egui::Context::default();
    theme::apply(&context);
    let mut install = Step::new(
        "install".into(),
        StepKind::Tool,
        "执行命令 · npm install".into(),
    );
    install.arguments = serde_json::json!({"command":"npm install --loglevel=info"}).to_string();
    install.detail = "执行中".into();
    let mut trace = trace(vec![install]);
    let waiting = advance(&context, &trace, 24);
    assert!(contains(&waiting, "等待命令输出…"));
    assert!(contains(&waiting, "运行中 ·"));
    trace.steps[0].output = serde_json::json!({"stdout":"Resolving dependencies\n", "stderr":"\u{1b}[32mDownloading 10%\rDownloading 50%\u{1b}[0m", "running":true}).to_string();
    let running = advance(&context, &trace, 4);
    assert!(contains(&running, "Resolving dependencies"));
    assert!(contains(&running, "Downloading 50%"));
    assert!(!contains(&running, "Downloading 10%"));
    let progress = running
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text.contains("Downloading 50%") => {
                Some(text)
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(
        progress.galley.job.sections[0].format.color,
        egui::Color32::from_gray(110),
        "stderr progress is not an error"
    );
    trace.steps[0].output = serde_json::json!({"stdout":(0..100).map(|n| format!("Downloading package {n}\n")).collect::<String>(),"stderr":"","running":true}).to_string();
    let tail = advance(&context, &trace, 4);
    assert!(contains(&tail, "Downloading package 99"));
    assert!(!contains(&tail, "Downloading package 0\n"));
    frame(&context, &trace, click_tag(&tail, "执行命令"));
    let expanded = advance(&context, &trace, 24);
    assert!(contains(&expanded, "Downloading package 0\n"));
    trace.steps[0].finish(StepStatus::Completed, "退出码 0");
    frame(&context, &trace, click_tag(&expanded, "执行命令"));
    let completed = advance(&context, &trace, 24);
    assert!(!contains(&completed, "运行中 ·"));
    assert!(!contains(&completed, "等待命令输出…"));
}
