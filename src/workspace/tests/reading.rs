use super::*;
use serde_json::Value;

fn read(workspace: &Workspace, args: &Value) -> Value {
    let result = workspace.execute("read_file", &args.to_string());
    let page: Value = serde_json::from_str(&result.output).unwrap();
    assert!(page.get("error").is_none(), "{args}: {page}");
    page
}

#[test]
fn a_page_holds_two_thousand_lines_unless_fewer_are_asked_for() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let rows: String = (1..=4_500).map(|n| format!("row {n}\n")).collect();
    fs::write(root.join("rows.txt"), rows).unwrap();
    let page = read(&workspace, &json!({"path":"rows.txt"}));
    let content = page["content"].as_str().unwrap();
    assert_eq!(content.lines().count(), 2_000);
    assert!(content.ends_with("2000: row 2000"), "{content}");
    assert_eq!(page["total_lines"], 4_500);
    assert_eq!(
        page["next_page_arguments"],
        json!({"path":"rows.txt","start_line":2_001})
    );
    assert!(page.get("page_cut").is_none());
    // The next page is as long as this one was asked to be.
    let page = read(&workspace, &json!({"path":"rows.txt","line_count":3}));
    assert_eq!(page["content"], "1: row 1\n2: row 2\n3: row 3");
    assert_eq!(
        page["next_page_arguments"],
        json!({"path":"rows.txt","start_line":4,"line_count":3})
    );
    let page = read(
        &workspace,
        &json!({"path":"rows.txt","start_line":4_499,"line_count":9_000}),
    );
    assert_eq!(page["content"], "4499: row 4499\n4500: row 4500");
    assert!(page.get("next_page_arguments").is_none());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn reading_on_from_page_to_page_misses_and_repeats_nothing() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    // Empty lines, and lines of every length up to the longest shown whole.
    let lines: Vec<String> = (0..900).map(|n| "字x".repeat(n * 7 % 2_049)).collect();
    fs::write(root.join("mixed.txt"), lines.join("\n")).unwrap();
    let mut args = json!({"path":"mixed.txt"});
    let mut seen = Vec::new();
    let mut pages = 0;
    loop {
        let page = read(&workspace, &args);
        let content = page["content"].as_str().unwrap();
        assert!(content.len() <= 64 * 1024, "{}", content.len());
        for line in content.split('\n') {
            let (number, text) = line.split_once(": ").unwrap();
            assert_eq!(number, (seen.len() + 1).to_string());
            seen.push(text.to_owned());
        }
        pages += 1;
        let Some(next) = page.get("next_page_arguments") else {
            break;
        };
        assert!(page["page_cut"].is_string(), "{next}");
        args = next.clone();
    }
    assert!(pages > 10, "{pages}");
    assert!(seen == lines);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_line_too_long_for_a_page_is_read_part_by_part_to_its_end() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let long = "数据x".repeat(5_000);
    fs::write(root.join("one.json"), &long).unwrap();
    fs::write(root.join("app.js"), format!("// header\n{long}\nend\n")).unwrap();
    // The text of a part, without its number and what stands for the rest.
    let part = |content: &str| {
        let (_, text) = content.split_once(": ").unwrap();
        let text = text
            .split_once("bytes before …] ")
            .map_or(text, |(_, text)| text);
        text.split(" …[").next().unwrap().to_owned()
    };
    let mut args = json!({"path":"one.json"});
    let mut whole = String::new();
    loop {
        let page = read(&workspace, &args);
        let content = page["content"].as_str().unwrap();
        assert!(content.len() < 8 * 1024 + 100, "{}", content.len());
        assert!(page["long_lines"].is_string());
        whole += &part(content);
        let Some(next) = page.get("next_page_arguments") else {
            break;
        };
        assert_eq!(next["start_line"], 1);
        assert!(
            content.ends_with(&format!(
                "…[{} more bytes on this line; line_offset {} goes on]",
                long.len() - whole.len(),
                whole.len()
            )),
            "{next}"
        );
        args = next.clone();
    }
    assert!(whole == long);
    // Among other lines it does not hide them; the rest of it is there to ask for, and
    // the lines after it come once it ends.
    let page = read(&workspace, &json!({"path":"app.js"}));
    let content = page["content"].as_str().unwrap();
    assert!(content.starts_with("1: // header\n2: 数据x"));
    assert!(content.ends_with("goes on]\n3: end"), "{content}");
    assert!(page.get("next_page_arguments").is_none());
    let within = |offset: usize| {
        read(
            &workspace,
            &json!({"path":"app.js","start_line":2,"line_offset":offset}),
        )
    };
    let page = within(8_000);
    assert!(!page["content"].as_str().unwrap().contains("3: end"));
    assert_eq!(page["next_page_arguments"]["start_line"], 2);
    let page = within(long.len() - 7);
    let content = page["content"].as_str().unwrap();
    assert!(
        content.ends_with("bytes before …] 数据x\n3: end"),
        "{content}"
    );
    assert!(page.get("next_page_arguments").is_none());
    // In the middle of a character, the part starts with it; past the end, there is none.
    assert_eq!(
        part(within(1).get("content").unwrap().as_str().unwrap())
            .chars()
            .next(),
        Some('数')
    );
    let past = within(1_000_000);
    assert!(past["content"].as_str().unwrap().ends_with("\n3: end"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_page_past_the_end_and_an_empty_file_say_so() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    fs::write(root.join("two.txt"), "one\ntwo\n").unwrap();
    fs::write(root.join("empty.txt"), "").unwrap();
    let page = read(&workspace, &json!({"path":"two.txt","start_line":3}));
    assert_eq!(page["content"], "");
    assert_eq!(page["total_lines"], 2);
    assert_eq!(
        page["note"],
        "start_line 3 is past the end; the last line is 2."
    );
    assert!(page.get("next_page_arguments").is_none());
    let page = read(&workspace, &json!({"path":"empty.txt"}));
    assert_eq!(page["note"], "The file is empty.");
    assert_eq!(page["total_lines"], 0);
    // GBK, with a note of its own.
    fs::write(root.join("gbk.txt"), b"\xc4\xe3\xba\xc3\xca\xc0\xbd\xe7\n").unwrap();
    let page = read(&workspace, &json!({"path":"gbk.txt","start_line":9}));
    let note = page["note"].as_str().unwrap();
    assert!(
        note.contains("the last line is 1.") && note.contains("GB"),
        "{note}"
    );
    fs::remove_dir_all(root).unwrap();
}
