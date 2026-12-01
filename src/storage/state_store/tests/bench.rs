//! Large-history benchmark: a chat built from a real ~18 000-message history is saved,
//! reloaded and edited. Run explicitly:
//!
//! `JANUS_BENCH_HISTORY=/tmp/jbench/r/full/history.jsonl cargo test --release --locked \
//!   large_history_benchmark -- --ignored --nocapture`
use super::*;
use std::time::Instant;

fn peak_rss_mib() -> f64 {
    // SAFETY: getrusage fills the struct it is given.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
    // macOS reports bytes, Linux kibibytes.
    let bytes = if cfg!(target_os = "macos") {
        usage.ru_maxrss as f64
    } else {
        usage.ru_maxrss as f64 * 1024.0
    };
    bytes / 1024.0 / 1024.0
}

#[test]
#[ignore = "benchmark: needs JANUS_BENCH_HISTORY (a JSONL file of {role, content})"]
fn large_history_benchmark() {
    let path = std::env::var("JANUS_BENCH_HISTORY")
        .unwrap_or_else(|_| "/tmp/jbench/r/full/history.jsonl".into());
    let Ok(source) = fs::read_to_string(&path) else {
        eprintln!("skipped: {path} not readable");
        return;
    };
    let baseline = peak_rss_mib();
    let mut chat = Chat::new(1);
    chat.title = "large history".into();
    let mut characters = 0;
    for line in source.lines().filter(|l| !l.trim().is_empty()) {
        let value: serde_json::Value = serde_json::from_str(line).unwrap();
        let content = value["content"].as_str().unwrap().to_owned();
        characters += content.chars().count();
        let role = match value["role"].as_str().unwrap() {
            "user" => crate::domain::Role::User,
            "assistant" => crate::domain::Role::Assistant,
            _ => crate::domain::Role::System,
        };
        chat.messages
            .push(crate::domain::Message::text(role, content));
    }
    drop(source);
    chat.touch();
    let messages = chat.messages.len();
    let mut state = SavedState::default();
    state.chats.push(chat);
    state.selected = Some(1);
    let built = peak_rss_mib();

    let directory = tempfile::tempdir().unwrap();
    let store = Store::new(directory.path().join("state.sqlite3"));
    let started = Instant::now();
    store.save(&state).unwrap();
    let first_save = started.elapsed();
    let db_bytes = fs::metadata(&store.path).unwrap().len();
    let after_save = peak_rss_mib();

    // One more exchange: an incremental save writes only the changed rows.
    state.chats[0].begin("新的问题".into());
    state.chats[0].append_answer("新的回答");
    let started = Instant::now();
    store.save(&state).unwrap();
    let incremental_save = started.elapsed();
    let expected = serde_json::to_value(&state).unwrap();
    drop(state);

    let reload = Store::new(store.path.clone());
    let started = Instant::now();
    let loaded = reload.load().unwrap();
    let load = started.elapsed();
    let after_load = peak_rss_mib();
    assert_eq!(serde_json::to_value(&loaded).unwrap(), expected);

    // What a new request costs before any model call: building its context.
    let started = Instant::now();
    let context = loaded.chats[0].context();
    let context_build = started.elapsed();
    assert_eq!(context.len(), messages + 3);

    println!(
        "JANUS-BENCH messages={messages} characters={characters} db_bytes={db_bytes} \
         first_save_ms={} incremental_save_ms={} load_ms={} context_ms={} \
         peak_rss_mib: baseline={baseline:.1} built={built:.1} after_save={after_save:.1} \
         after_load={after_load:.1}",
        first_save.as_millis(),
        incremental_save.as_millis(),
        load.as_millis(),
        context_build.as_millis(),
    );
}
