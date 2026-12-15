use super::links;

#[test]
fn links_are_found_in_prose_and_trimmed_of_the_sentence_around_them() {
    assert_eq!(
        links(
            "看看 https://example.com/a。还有(https://en.wikipedia.org/wiki/Rust_(programming_language)), 和 <https://docs.rs/egui>."
        ),
        [
            "https://example.com/a",
            "https://en.wikipedia.org/wiki/Rust_(programming_language)",
            "https://docs.rs/egui",
        ]
    );
    assert_eq!(
        links("[docs](https://example.com/guide?x=1&y=2) and https://example.com/guide?x=1&y=2!"),
        ["https://example.com/guide?x=1&y=2"]
    );
    assert_eq!(
        links("读一下https://example.com/中文路径，谢谢"),
        ["https://example.com/中文路径"]
    );
    // Curly quotes, as input methods and smart quotes write them, are not the link's.
    assert_eq!(
        links("帮我看看“https://example.com/a”和‘https://example.com/b’"),
        ["https://example.com/a", "https://example.com/b"]
    );
}

#[test]
fn links_in_code_local_addresses_and_glued_words_are_left_alone() {
    let text = "Run `curl https://api.example.com/v1` or\n```\nwget https://example.org/file\n```\n\
        my server at http://localhost:3000/ and http://192.168.1.4/ and http://[::1]:8080/ \
        and http://intranet/ and xhttps://example.net/ — but read https://example.com/ok";
    assert_eq!(links(text), ["https://example.com/ok"]);
}

#[test]
fn at_most_three_links_are_read() {
    let text = (1..=5)
        .map(|n| format!("https://example.com/{n}"))
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(links(&text).len(), 3);
    assert!(links("no links here, just http and https").is_empty());
}

#[test]
fn a_search_query_is_the_message_on_one_line_cut_at_a_word() {
    use super::query;
    assert_eq!(
        query("  what is new\n in  egui?  ").as_deref(),
        Some("what is new in egui?")
    );
    assert_eq!(query(" \n "), None);
    let long = "word ".repeat(60);
    let cut = query(&long).unwrap();
    assert!(cut.len() <= 200 && cut.ends_with("word"), "{cut}");
    assert_eq!(query(&"字".repeat(300)).unwrap().chars().count(), 200);
}
