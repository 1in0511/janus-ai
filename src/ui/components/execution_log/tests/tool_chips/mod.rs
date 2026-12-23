mod diffs;
mod interactions;
mod progress;
mod runs;

use super::*;
use crate::domain::changes::FileChange;

fn tool(id: &str, title: &str, arguments: serde_json::Value, output: serde_json::Value) -> Step {
    let mut step = Step::new(id.into(), StepKind::Tool, title.into());
    step.arguments = arguments.to_string();
    step.output = output.to_string();
    step.finish(StepStatus::Completed, "执行完成");
    step
}

fn trace(steps: Vec<Step>) -> Trace {
    Trace {
        message: 1,
        request: 9,
        steps,
    }
}

fn point(output: &egui::FullOutput, text: &str) -> egui::Pos2 {
    output
        .shapes
        .iter()
        .rev()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text_shape) if text_shape.galley.job.text == text => {
                Some(text_shape.pos + text_shape.galley.size() / 2.)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing {text}"))
}

fn click(pos: egui::Pos2) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(pos),
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        },
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        },
    ]
}

fn fixture() -> Trace {
    let mut write = tool(
        "write",
        "写入文件 · page.html",
        serde_json::json!({"path":"page.html","content":"<h1>New</h1>\n"}),
        serde_json::json!({"written_bytes":13}),
    );
    write.change = Some(FileChange {
        path: "page.html".into(),
        before: Some("<h1>Old</h1>\n".into()),
        after: "<h1>New</h1>\n".into(),
    });
    trace(vec![
        tool(
            "run",
            "执行命令 · cargo check",
            serde_json::json!({"command":"cargo check","working_directory":"."}),
            serde_json::json!({"stdout":"checks passed","stderr":"","exit_code":0}),
        ),
        write,
    ])
}
