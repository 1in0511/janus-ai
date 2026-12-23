use super::*;
use crate::ui::theme;

fn session() -> TerminalSnapshot {
    TerminalSnapshot {
        session_id: "term-test".into(),
        command: "npm run dev".into(),
        working_directory: "/workspace".into(),
        status: TerminalStatus::Running,
        stdout: "server ready".into(),
        stderr: "server warning".into(),
        cursor: 1,
        truncated: false,
        stdout_file: None,
        stderr_file: None,
        exit_code: None,
        error: None,
        started_at: crate::domain::execution::timestamp(),
        finished_at: None,
    }
}

fn frame(
    context: &egui::Context,
    sessions: &[TerminalSnapshot],
    events: Vec<egui::Event>,
) -> (egui::FullOutput, Option<String>, f32) {
    let mut action = None;
    let mut height = 0.;
    let output = context.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(600., 800.),
            )),
            events,
            ..Default::default()
        },
        |context| {
            egui::CentralPanel::default().show(context, |ui| {
                let top = ui.cursor().top();
                action = show(ui, sessions, &mut None);
                height = ui.cursor().top() - top;
            });
        },
    );
    (output, action, height)
}

fn contains(output: &egui::FullOutput, text: &str) -> bool {
    output.shapes.iter().any(|shape| {
        matches!(&shape.shape, egui::Shape::Text(shape) if shape.galley.job.text.contains(text))
    })
}

fn click_header(output: &egui::FullOutput) -> Vec<egui::Event> {
    let pos = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text.starts_with("终端 ·") => {
                Some(text.pos + text.galley.size() / 2.)
            }
            _ => None,
        })
        .unwrap();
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

#[test]
fn terminals_start_fully_collapsed_and_output_updates_preserve_manual_folding() {
    let context = egui::Context::default();
    theme::apply(&context);
    egui_extras::install_image_loaders(&context);
    let mut sessions = vec![session()];
    for status in [TerminalStatus::Starting, TerminalStatus::Running] {
        sessions[0].status = status;
        let (output, _, height) = frame(&context, &sessions, vec![]);
        assert!(contains(&output, "终端 ·"));
        assert!(height <= 32., "collapsed terminal height: {height}");
        for text in ["npm run dev", "server ready", "server warning", "工作目录"] {
            assert!(!contains(&output, text));
        }
    }
    let collapsed = frame(&context, &sessions, vec![]).0;
    let (expanded, _, height) = frame(&context, &sessions, click_header(&collapsed));
    assert!(height > 100.);
    for text in ["npm run dev", "server ready", "server warning"] {
        assert!(contains(&expanded, text));
    }
    frame(&context, &sessions, click_header(&expanded));
    sessions[0].stdout.push_str("\nnew server output");
    let (folded, _, height) = frame(&context, &sessions, vec![]);
    assert!(height <= 32.);
    for text in ["server ready", "new server output", "server warning"] {
        assert!(!contains(&folded, text));
    }
}

#[test]
fn ended_terminals_disappear_even_if_they_were_expanded() {
    let context = egui::Context::default();
    theme::apply(&context);
    egui_extras::install_image_loaders(&context);
    let mut sessions = vec![session()];
    frame(&context, &sessions, vec![]);
    let collapsed = frame(&context, &sessions, vec![]).0;
    frame(&context, &sessions, click_header(&collapsed));
    for status in [
        TerminalStatus::Stopped,
        TerminalStatus::Failed,
        TerminalStatus::Exited,
    ] {
        sessions[0].status = status;
        let (output, _, height) = frame(&context, &sessions, vec![]);
        assert_eq!(height, 0., "{status:?} terminals leave no empty space");
        assert!(!contains(&output, "终端 ·"));
        assert!(!contains(&output, "server ready"));
    }
    let mut running = session();
    running.session_id = "term-running".into();
    sessions.push(running);
    sessions[0].status = TerminalStatus::Failed;
    let (output, _, height) = frame(&context, &sessions, vec![]);
    assert!(!contains(&output, "term-test"));
    assert!(contains(&output, "term-running"));
    assert!(height <= 32.);
}
