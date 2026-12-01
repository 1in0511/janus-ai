//! Large-history interaction benchmark: frames of the conversation page for a chat of
//! ~18 000 messages, as loaded from a real history. Run explicitly:
//!
//! `JANUS_BENCH_HISTORY=/tmp/jbench/r/full/history.jsonl cargo test --release --locked \
//!   large_history_frames -- --ignored --nocapture`
use super::*;

#[test]
#[ignore = "benchmark: needs JANUS_BENCH_HISTORY (a JSONL file of {role, content})"]
fn large_history_frames() {
    let path = std::env::var("JANUS_BENCH_HISTORY")
        .unwrap_or_else(|_| "/tmp/jbench/r/full/history.jsonl".into());
    let Ok(source) = std::fs::read_to_string(&path) else {
        eprintln!("skipped: {path} not readable");
        return;
    };
    let mut app = app();
    for line in source.lines().filter(|l| !l.trim().is_empty()) {
        let value: serde_json::Value = serde_json::from_str(line).unwrap();
        let role = if value["role"] == "user" {
            Role::User
        } else {
            Role::Assistant
        };
        app.state.chats[0]
            .messages
            .push(Message::text(role, value["content"].as_str().unwrap()));
    }
    drop(source);
    app.state.chats[0].touch();
    let context = egui::Context::default();
    let mut times = Vec::new();
    let mut shapes = 0;
    for _ in 0..20 {
        let started = Instant::now();
        shapes = chat_frame(&mut app, &context, Vec::new()).shapes.len();
        times.push(started.elapsed());
    }
    // The newest message is on screen.
    let newest = app.state.chats[0].messages.last().unwrap().content.clone();
    let probe: String = newest.chars().take(6).collect();
    let drawn = format!("{:?}", chat_frame(&mut app, &context, Vec::new()).shapes);
    println!(
        "JANUS-BENCH-FRAMES shapes={shapes} newest_text_drawn={}",
        drawn.contains(&probe)
    );
    // Scroll up through the history: each frame lays out newly visible messages.
    let mut scrolls = Vec::new();
    for _ in 0..20 {
        let started = Instant::now();
        chat_frame(
            &mut app,
            &context,
            vec![
                egui::Event::PointerMoved(egui::pos2(450., 300.)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Page,
                    delta: egui::vec2(0., 3.),
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        scrolls.push(started.elapsed());
    }
    let ms = |d: &Duration| d.as_secs_f64() * 1000.;
    let steady = &times[5..];
    println!(
        "JANUS-BENCH-FRAMES messages={} first_frame_ms={:.1} steady_frame_ms_max={:.1} \
         steady_frame_ms_mean={:.2} scroll_frame_ms_max={:.1} scroll_frame_ms_mean={:.2}",
        app.state.chats[0].messages.len(),
        ms(&times[0]),
        steady.iter().map(ms).fold(0., f64::max),
        steady.iter().map(ms).sum::<f64>() / steady.len() as f64,
        scrolls.iter().map(ms).fold(0., f64::max),
        scrolls.iter().map(ms).sum::<f64>() / scrolls.len() as f64,
    );
}
