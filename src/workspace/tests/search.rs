use super::*;

#[test]
fn search_and_globs_are_bounded_skip_binary_and_do_not_follow_symlinks() {
    let root = fixture();
    let outside = fixture();
    let workspace = Workspace::open(&root).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir(root.join("src/nested")).unwrap();
    fs::create_dir(root.join(".hidden")).unwrap();
    fs::write(root.join("main.cpp"), "BubbleSort\nvalue=12\n").unwrap();
    fs::write(root.join("src/index.html"), "BubbleSort\n").unwrap();
    fs::write(root.join(".hidden/private.cpp"), "BubbleSort\n").unwrap();
    fs::write(root.join("binary"), [0xff, 0xfe]).unwrap();
    fs::write(root.join("nul-binary"), b"BubbleSort\0binary").unwrap();
    fs::write(root.join("src/nested/more.txt"), "nested text").unwrap();
    fs::write(outside.join("external.cpp"), "BubbleSort outside").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, root.join("linked")).unwrap();
    let get = |name, args: serde_json::Value| -> serde_json::Value {
        serde_json::from_str(&workspace.execute(name, &args.to_string()).output).unwrap()
    };
    let glob = get("glob_files", json!({"pattern":"**/*.cpp"}));
    assert_eq!(glob["matches"], json!(["main.cpp"]));
    let scoped = get("glob_files", json!({"path":"src","pattern":"nested/*.txt"}));
    assert_eq!(scoped["matches"], json!(["src/nested/more.txt"]));
    let binary = get(
        "search_files",
        json!({"path":"nul-binary","pattern":"BubbleSort"}),
    );
    assert_eq!(binary["skipped_files"], 1);
    assert!(binary["matches"].as_array().unwrap().is_empty());
    let regex = get(
        "search_files",
        json!({"pattern":"value=\\d+","regex":true,"glob":"**/*.cpp"}),
    );
    assert_eq!(regex["matches"][0]["line"], 2);
    let limited = get(
        "search_files",
        json!({"pattern":"bubblesort","case_insensitive":true,"limit":1}),
    );
    assert_eq!(limited["matches"].as_array().unwrap().len(), 1);
    assert_eq!(limited["truncated"], true);
    let hidden = get(
        "glob_files",
        json!({"pattern":"**/*.cpp","include_hidden":true}),
    );
    assert_eq!(hidden["matches"].as_array().unwrap().len(), 2);
    fs::write(root.join("call.txt"), "sort(list)\n").unwrap();
    let call = get("search_files", json!({"pattern":"(","regex":true}));
    assert_eq!(call["matches"][0]["path"], "call.txt", "{call}");
    assert!(call["note"].as_str().unwrap().contains("plain text"));
    // A long log is searched as read_file reads it.
    let log: String = (1..=200_000)
        .map(|line| match line {
            123_456 => "ERROR disk full\n".to_owned(),
            _ => format!("line {line} ok\n"),
        })
        .collect();
    fs::write(root.join("app.log"), log).unwrap();
    let found = get("search_files", json!({"path":"app.log","pattern":"ERROR"}));
    assert_eq!(found["matches"][0]["line"], 123_456, "{found}");
    assert_eq!(found["skipped_files"], 0);
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(outside).unwrap();
}

#[test]
fn a_folder_s_own_gitignore_applies_below_it() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    for folder in ["packages/web/dist", "packages/web/src", "other/dist"] {
        fs::create_dir_all(root.join(folder)).unwrap();
    }
    fs::write(root.join(".gitignore"), "*.log\n").unwrap();
    fs::write(
        root.join("packages/web/.gitignore"),
        "dist/\n/notes.txt\n!keep.log\n",
    )
    .unwrap();
    for file in [
        "packages/web/dist/bundle.js",
        "packages/web/src/app.js",
        "packages/web/notes.txt",
        "packages/web/src/notes.txt",
        "packages/web/keep.log",
        "packages/web/debug.log",
        "other/dist/x.js",
        "top.log",
    ] {
        fs::write(root.join(file), "needle\n").unwrap();
    }
    let get = |args: serde_json::Value| -> Vec<String> {
        let result: serde_json::Value =
            serde_json::from_str(&workspace.execute("search_files", &args.to_string()).output)
                .unwrap();
        result["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["path"].as_str().unwrap().to_owned())
            .collect()
    };
    let expected = [
        "other/dist/x.js",
        "packages/web/keep.log",
        "packages/web/src/app.js",
        "packages/web/src/notes.txt",
    ];
    assert_eq!(get(json!({"pattern":"needle"})), expected);
    // Searching inside the folder, or below it, follows the same files.
    assert_eq!(
        get(json!({"path":"packages/web","pattern":"needle"})),
        expected[1..]
    );
    assert_eq!(
        get(json!({"path":"packages/web/src","pattern":"needle"})),
        expected[2..]
    );
    let mut files = workspace.files(100);
    files.sort();
    assert_eq!(files, expected);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn searches_skip_what_gitignore_lists_and_clip_long_lines() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    fs::create_dir_all(root.join("dist")).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join(".gitignore"), "dist/\n*.log\n!keep.log\n").unwrap();
    fs::write(root.join("src/app.js"), "const needle = 1;\n").unwrap();
    let minified = format!("{}needle{}", "a".repeat(5000), "b".repeat(5000));
    fs::write(root.join("dist/app.min.js"), &minified).unwrap();
    fs::write(root.join("debug.log"), "needle\n").unwrap();
    fs::write(root.join("keep.log"), "needle\n").unwrap();
    let get = |name, args: serde_json::Value| -> serde_json::Value {
        serde_json::from_str(&workspace.execute(name, &args.to_string()).output).unwrap()
    };
    let paths = |result: &serde_json::Value| -> Vec<String> {
        result["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["path"].as_str().or(m.as_str()).unwrap().to_owned())
            .collect()
    };
    let found = get("search_files", json!({"pattern":"needle"}));
    assert_eq!(paths(&found), ["keep.log", "src/app.js"]);
    assert_eq!(found["gitignored_entries"], 2);
    // Whether something was found or not, the result says where it did not look.
    assert!(
        found["note"].as_str().unwrap().contains(".gitignore"),
        "{found}"
    );
    let logs = get("search_files", json!({"pattern":"needle","glob":"debug.*"}));
    assert!(paths(&logs).is_empty());
    assert!(
        logs["note"].as_str().unwrap().contains(".gitignore"),
        "{logs}"
    );
    let globbed = get("glob_files", json!({"pattern":"**/*.js"}));
    assert_eq!(paths(&globbed), ["src/app.js"]);
    // Asked for by name, or with include_hidden, what is ignored is still searched;
    // a long line comes back as the part around the match.
    let inside = get("search_files", json!({"path":"dist","pattern":"needle"}));
    let line = inside["matches"][0]["text"].as_str().unwrap();
    assert!(
        line.len() < 400 && line.starts_with('…') && line.ends_with('…'),
        "{line}"
    );
    assert!(line.contains("aneedleb"));
    // A match that runs across the line shows only its start.
    let wide = get(
        "search_files",
        json!({"path":"dist","pattern":"a.*b","regex":true}),
    );
    let line = wide["matches"][0]["text"].as_str().unwrap();
    assert!(line.len() < 1000, "{}", line.len());
    assert_eq!(wide["truncated"], false);
    let everything = get(
        "search_files",
        json!({"pattern":"needle","include_hidden":true}),
    );
    assert_eq!(paths(&everything).len(), 4);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_file_with_very_long_lines_can_still_be_read() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let long = "x".repeat(200_000);
    fs::write(root.join("app.min.js"), format!("// header\n{long}\nend\n")).unwrap();
    let read: serde_json::Value = serde_json::from_str(
        &workspace
            .execute("read_file", &json!({"path":"app.min.js"}).to_string())
            .output,
    )
    .unwrap();
    let content = read["content"].as_str().unwrap();
    assert!(content.starts_with("1: // header\n2: xxx"), "{read}");
    assert!(content.contains(&format!(
        " …[{} more bytes on this line; line_offset 8192 goes on]\n3: end",
        200_000 - 8 * 1024
    )));
    assert!(read["long_lines"].is_string());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn matches_can_come_with_the_lines_around_them() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let text: String = (1..=12).map(|n| format!("line {n}\n")).collect();
    let text = text
        .replace("line 5\n", "line 5 hit\n")
        .replace("line 7\n", "line 7 hit\n");
    fs::write(root.join("notes.txt"), text).unwrap();
    let search = |args: serde_json::Value| -> serde_json::Value {
        serde_json::from_str(&workspace.execute("search_files", &args.to_string()).output).unwrap()
    };
    let plain = search(json!({"pattern":"hit"}));
    assert!(plain["matches"][0].get("before").is_none());
    let near = search(json!({"pattern":"hit","context_lines":2}));
    let matches = near["matches"].as_array().unwrap();
    assert_eq!(matches.len(), 2);
    assert_eq!(matches[0]["line"], 5);
    assert_eq!(matches[0]["before"], json!(["line 3", "line 4"]));
    // The line between two matches is shown once, after the first.
    assert_eq!(matches[0]["after"], json!(["line 6"]));
    assert_eq!(matches[1]["line"], 7);
    assert!(matches[1].get("before").is_none());
    assert_eq!(matches[1]["after"], json!(["line 8", "line 9"]));
    let capped = search(json!({"pattern":"line 1\\b","regex":true,"context_lines":50}));
    assert_eq!(capped["matches"][0]["after"].as_array().unwrap().len(), 10);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_files_at_offers_skip_what_searches_skip() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    for folder in ["src/ui", "node_modules/x", ".hidden", "dist"] {
        fs::create_dir_all(root.join(folder)).unwrap();
    }
    for file in [
        "README.md",
        "src/main.rs",
        "src/ui/view.rs",
        "node_modules/x/index.js",
        ".hidden/secret",
        "dist/app.js",
    ] {
        fs::write(root.join(file), "").unwrap();
    }
    fs::write(root.join(".gitignore"), "dist/\n").unwrap();
    let files = workspace.files(100);
    assert!(
        files.starts_with(&["README.md".to_owned()]),
        "shallower first: {files:?}"
    );
    for wanted in ["src/main.rs", "src/ui/view.rs"] {
        assert!(files.iter().any(|file| file == wanted), "{files:?}");
    }
    for unwanted in ["node_modules", ".hidden", ".gitignore", "dist"] {
        assert!(
            !files.iter().any(|file| file.starts_with(unwanted)),
            "{files:?}"
        );
    }
    assert_eq!(workspace.files(2).len(), 2);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn globs_take_braces_brackets_a_leading_dot_slash_and_named_hidden_files() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    for (path, text) in [
        ("web/app.ts", "oldName()"),
        ("web/view.tsx", "oldName()"),
        ("web/legacy.js", "oldName()"),
        ("app/[id]/page.tsx", "oldName()"),
        (".eslintrc.json", "{\"no-console\": 1}"),
        (".env.example", "KEY="),
        (".github/workflows/ci.yml", "on: push"),
        (".git/config", "[core]"),
    ] {
        fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
        fs::write(root.join(path), text).unwrap();
    }
    let get = |name, args: serde_json::Value| -> serde_json::Value {
        serde_json::from_str(&workspace.execute(name, &args.to_string()).output).unwrap()
    };
    let found = |value: serde_json::Value| -> Vec<String> {
        value["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m.get("path").unwrap_or(m).as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        found(get("glob_files", json!({"pattern":"**/*.{ts,tsx}"}))),
        ["app/[id]/page.tsx", "web/app.ts", "web/view.tsx"]
    );
    assert_eq!(
        found(get(
            "search_files",
            json!({"pattern":"oldName","glob":"./web/*.{js,ts}"})
        )),
        ["web/app.ts", "web/legacy.js"]
    );
    assert_eq!(
        found(get("glob_files", json!({"pattern":"app/[id]/*.tsx"}))),
        ["app/[id]/page.tsx"]
    );
    // Hidden files are left out, and said to be, unless the glob names them.
    let missed = get("search_files", json!({"pattern":"no-console"}));
    assert!(found(missed.clone()).is_empty());
    assert!(
        missed["note"].as_str().unwrap().contains("hidden"),
        "{missed}"
    );
    assert_eq!(
        found(get(
            "search_files",
            json!({"pattern":"no-console","glob":"**/.eslintrc*"})
        )),
        [".eslintrc.json"]
    );
    assert_eq!(
        found(get("glob_files", json!({"pattern":".env*"}))),
        [".env.example"]
    );
    assert_eq!(
        found(get("glob_files", json!({"pattern":".github/**/*.yml"}))),
        [".github/workflows/ci.yml"]
    );
    assert!(found(get("glob_files", json!({"pattern":".git/*"}))).is_empty());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn globs_may_repeat_the_path_and_never_walk_into_git_or_folders_they_cannot_reach() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    fs::create_dir_all(root.join("src/app")).unwrap();
    fs::create_dir_all(root.join(".git/objects")).unwrap();
    fs::create_dir_all(root.join("vendor/deep")).unwrap();
    fs::write(root.join("src/app/page.ts"), "export const X = 1;\n").unwrap();
    fs::write(root.join(".git/objects/page.ts"), "export const X = 1;\n").unwrap();
    for index in 0..30 {
        fs::write(root.join(format!("vendor/deep/{index}.ts")), "X").unwrap();
    }
    let get = |name, args: serde_json::Value| -> serde_json::Value {
        serde_json::from_str(&workspace.execute(name, &args.to_string()).output).unwrap()
    };
    let repeated = get("glob_files", json!({"path":"src","pattern":"src/**/*.ts"}));
    assert_eq!(repeated["matches"], json!(["src/app/page.ts"]));
    let hidden = get(
        "search_files",
        json!({"pattern":"export const X","include_hidden":true}),
    );
    assert_eq!(hidden["matches"].as_array().unwrap().len(), 1, "{hidden}");
    assert_eq!(hidden["matches"][0]["path"], "src/app/page.ts");
    assert!(crate::workspace::tools::search::may_hold_for_tests(
        "src/app/**/*.ts",
        "src/app/x"
    ));
    assert!(!crate::workspace::tools::search::may_hold_for_tests(
        "src/app/**/*.ts",
        "vendor"
    ));
    assert!(crate::workspace::tools::search::may_hold_for_tests(
        "*.ts",
        "vendor/deep"
    ));
    assert!(!crate::workspace::tools::search::may_hold_for_tests(
        "src/*.ts", "src/app"
    ));
}

#[test]
fn a_folder_that_cannot_be_read_is_left_out_and_gbk_text_is_searched() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/main.c"), "int needle = 1;\n").unwrap();
    // "你好 needle" in GBK, as a legacy Chinese project keeps its sources.
    fs::write(root.join("src/legacy.c"), b"\xc4\xe3\xba\xc3 needle\n").unwrap();
    fs::create_dir(root.join("pgdata")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root.join("pgdata"), fs::Permissions::from_mode(0o000)).unwrap();
    }
    let get = |args: serde_json::Value| -> serde_json::Value {
        serde_json::from_str(&workspace.execute("search_files", &args.to_string()).output).unwrap()
    };
    let found = get(json!({"pattern":"needle"}));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root.join("pgdata"), fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert!(found.get("error").is_none(), "{found}");
    let paths: Vec<&str> = found["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["src/legacy.c", "src/main.c"], "{found}");
    assert!(
        found["matches"][0]["text"]
            .as_str()
            .unwrap()
            .contains("你好")
    );
    let counted = get(json!({"pattern":"好\\s+n[a-z]+","output":"count"}));
    assert_eq!(
        counted["matches"],
        json!([{"path":"src/legacy.c","count":1}]),
        "{counted}"
    );
}

#[cfg(unix)]
#[test]
fn large_binary_files_do_not_use_up_what_search_reads_of_long_files() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    // Files of 50 MiB of zeros, which take no room on disk, before a long log.
    for index in 0..6 {
        let file = fs::File::create(root.join(format!("a{index}.bin"))).unwrap();
        file.set_len(50 << 20).unwrap();
    }
    let log: String = (1..=600_000)
        .map(|line| match line {
            500_000 => "ERROR disk full\n".to_owned(),
            _ => format!("line {line} ok\n"),
        })
        .collect();
    fs::write(root.join("z.log"), log).unwrap();
    let found: serde_json::Value = serde_json::from_str(
        &workspace
            .execute("search_files", &json!({"pattern":"ERROR"}).to_string())
            .output,
    )
    .unwrap();
    assert_eq!(found["matches"][0]["line"], 500_000, "{found}");
    assert_eq!(found["skipped_files"], 6);
    fs::remove_dir_all(root).unwrap();
}

/// Runs `search_files` or `glob_files` and gives its result.
fn run(workspace: &Workspace, name: &str, args: serde_json::Value) -> serde_json::Value {
    serde_json::from_str(&workspace.execute(name, &args.to_string()).output).unwrap()
}

/// The paths of a result, whichever way it lists them.
fn paths(result: &serde_json::Value) -> Vec<&str> {
    let matches = result["matches"].as_array();
    matches
        .unwrap_or_else(|| panic!("{result}"))
        .iter()
        .map(|found| found.get("path").unwrap_or(found).as_str().unwrap())
        .collect()
}

#[test]
fn a_pattern_is_a_regular_expression_unless_told_otherwise() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    // Twenty patterns as they are written for searching code, each with a line it finds.
    let patterns = [
        (r"vec!\[", "let list = vec![1, 2];"),
        (r"#\[derive", "#[derive(Debug)]"),
        (r"#\[tokio::test\]", "#[tokio::test]"),
        (r"struct [A-Z][a-z]+", "pub struct Point(u8);"),
        (r"\$\{", "echo ${HOME}"),
        (r"unwrap_or(_else)?", "value.unwrap_or_else(Vec::new)"),
        (r"assert(_eq)?!", "assert_eq!(left, right);"),
        (r"colou?r", "background color"),
        (r"[Tt]odo", "// Todo: tidy up"),
        (r"Option<[A-Z]", "fn find() -> Option<String>;"),
        (r"\{\}", "impl Drop for Guard {}"),
        (r"&mut self\)", "fn close(&mut self) -> u8;"),
        (r"T{2}", "HTTP"),
        (r"x{1,3}", "maximum"),
        (r"fn (open|close)", "fn open(path: &str);"),
        (r"^import .* from", "import { a } from 'b';"),
        (r"\bid\b", "user.id = 7"),
        (r"\d+\.\d+", "version 1.25"),
        (r"\w+\(\)$", "start()"),
        (r"return;$", "    return;"),
    ];
    fs::create_dir_all(root.join("src/deep")).unwrap();
    let mut texts = [String::new(), String::new(), String::new()];
    for (index, (_, line)) in patterns.iter().enumerate() {
        texts[index % 3].push_str(&format!("{line}\nnothing here\n"));
    }
    let names = ["src/a.rs", "src/deep/b.rs", "z.txt"];
    for (name, text) in names.iter().zip(&texts) {
        fs::write(root.join(name), text).unwrap();
    }
    for (pattern, line) in patterns {
        let expression = regex::Regex::new(pattern).unwrap();
        let expected: Vec<(&str, usize)> = names
            .iter()
            .zip(&texts)
            .flat_map(|(name, text)| {
                text.lines()
                    .enumerate()
                    .filter(|(_, line)| expression.is_match(line))
                    .map(|(index, _)| (*name, index + 1))
                    .collect::<Vec<_>>()
            })
            .collect();
        assert!(!expected.is_empty(), "{pattern} is to find {line}");
        let found = run(&workspace, "search_files", json!({"pattern":pattern}));
        let lines: Vec<(&str, usize)> = found["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| {
                (
                    entry["path"].as_str().unwrap(),
                    entry["line"].as_u64().unwrap() as usize,
                )
            })
            .collect();
        assert_eq!(lines, expected, "{pattern}");
        assert_eq!(found["total_matches"], expected.len(), "{pattern}");
        assert_eq!(found["truncated"], false);
        assert!(found.get("note").is_none(), "{found}");
        // Told that it is plain text, it is looked for as written, and is not there.
        let plain = run(
            &workspace,
            "search_files",
            json!({"pattern":pattern,"regex":false}),
        );
        assert!(paths(&plain).is_empty(), "{plain}");
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_pattern_found_only_as_written_is_searched_as_plain_text_and_the_result_says_so() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    fs::write(
        root.join("main.rs"),
        "fn foo(x: u8) {}\na.b(c);\nlet a = b || c;\nlist[0] += 1;\nrender_page()\nrender();\n",
    )
    .unwrap();
    let get = |args| run(&workspace, "search_files", args);
    for (pattern, line) in [
        // No expression at all, one that finds something else, one that every line holds.
        ("foo(", 1),
        ("a.b(c)", 2),
        ("b || c", 3),
        ("list[0] += 1", 4),
        // As an expression this is `render`, and `render_page` as well.
        ("render()", 6),
    ] {
        let found = get(json!({"pattern":pattern}));
        assert_eq!(found["total_matches"], 1, "{pattern}: {found}");
        assert_eq!(found["matches"][0]["line"], line, "{pattern}: {found}");
        assert!(
            found["note"].as_str().unwrap().contains("plain text"),
            "{pattern}: {found}"
        );
    }
    // Nothing either way: the note says how it was read only where that matters.
    let nothing = get(json!({"pattern":"bar("}));
    assert!(paths(&nothing).is_empty());
    assert!(
        nothing["note"].as_str().unwrap().contains("unclosed group"),
        "{nothing}"
    );
    let nothing = get(json!({"pattern":"x || y"}));
    assert!(paths(&nothing).is_empty(), "{nothing}");
    let nothing = get(json!({"pattern":"nowhere"}));
    assert!(nothing.get("note").is_none(), "{nothing}");
    // An empty line is a fair thing to look for; an empty pattern is not.
    fs::write(root.join("gap.txt"), "one\n\ntwo\n").unwrap();
    let gap = get(json!({"pattern":"^$"}));
    assert_eq!(gap["matches"][0]["line"], 2, "{gap}");
    assert_eq!(gap["total_matches"], 1);
    assert!(get(json!({"pattern":""})).get("error").is_some());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_pattern_may_span_lines() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    fs::write(
        root.join("unix.rs"),
        "struct A {\n    id: u8,\n    name: u8,\n}\nstruct B {\n    name: u8,\n}\n",
    )
    .unwrap();
    fs::write(
        root.join("windows.rs"),
        "struct C {\r\n    id: u8,\r\n}\r\n",
    )
    .unwrap();
    let get = |args| run(&workspace, "search_files", args);
    // By itself a pattern stays within a line, `[^}]` and `\s` included.
    for pattern in [r"struct \w+ \{[^}]*id", r"\{\s+id"] {
        assert_eq!(get(json!({"pattern":pattern}))["total_matches"], 0);
    }
    let spanning = json!({"pattern":r"struct \w+ \{[^}]*id","multiline":true});
    let found = get(spanning);
    assert_eq!(paths(&found), ["unix.rs", "windows.rs"], "{found}");
    assert_eq!(found["matches"][0]["text"], "struct A {\n    id: u8,");
    assert_eq!(found["matches"][1]["text"], "struct C {\n    id: u8,");
    // Where such a match ends is said, as the lines after it are not numbered.
    let around = get(json!({"pattern":r"struct \w+ \{[^}]*\}","multiline":true,"context_lines":1}));
    let place = |at: usize| {
        let entry = &around["matches"][at];
        (entry["line"].clone(), entry["end_line"].clone())
    };
    assert_eq!(place(0), (json!(1), json!(4)), "{around}");
    assert_eq!(place(1), (json!(5), json!(7)), "{around}");
    let within = get(json!({"pattern":"id: u8","multiline":true}));
    assert!(within["matches"][0].get("end_line").is_none(), "{within}");
    let any = get(json!({"pattern":r"struct B.*name","multiline":true}));
    assert_eq!(any["matches"][0]["line"], 5, "{any}");
    // One with a line break in it can only be meant so, as plain text too.
    for pattern in [r"\{\n\s+id", "{\n    id: u8,"] {
        let found = get(json!({"pattern":pattern}));
        assert_eq!(found["total_matches"], 2, "{pattern}: {found}");
        assert_eq!(found["matches"][0]["line"], 1);
    }
    // Several matches in a line are one, as without multiline.
    let once = get(json!({"pattern":"u8","multiline":true}));
    assert_eq!(once["total_matches"], 4, "{once}");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn pages_of_a_result_join_without_gap_or_overlap() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    for file in 0..23 {
        fs::create_dir_all(root.join(format!("part{}", file % 4))).unwrap();
        let text: String = (0..40)
            .map(|line| match (line * 7 + file) % 5 {
                0 => format!("needle {file} {line}\n"),
                _ => format!("other {file} {line}\n"),
            })
            .collect();
        fs::write(root.join(format!("part{}/file{file}.txt", file % 4)), text).unwrap();
    }
    let all = |name: &str, args: serde_json::Value, limit: usize| {
        let mut entries = Vec::new();
        let mut offset = Some(0);
        while let Some(from) = offset {
            let mut args = args.clone();
            args["offset"] = json!(from);
            args["limit"] = json!(limit);
            let page = run(&workspace, name, args);
            let given = page["matches"].as_array().unwrap();
            assert!(!given.is_empty() && given.len() <= limit, "{page}");
            entries.extend(given.iter().cloned());
            offset = page["next_offset"].as_u64();
            assert_eq!(page["truncated"], offset.is_some());
            assert!(offset.is_none_or(|next| next == entries.len() as u64));
        }
        entries
    };
    for (name, args, total) in [
        ("search_files", json!({"pattern":"needle"}), 184),
        (
            "search_files",
            json!({"pattern":"needle","context_lines":3}),
            184,
        ),
        (
            "search_files",
            json!({"pattern":"needle","output":"files"}),
            23,
        ),
        (
            "search_files",
            json!({"pattern":"needle","output":"count"}),
            23,
        ),
        ("glob_files", json!({"pattern":"**/*.txt"}), 23),
    ] {
        let whole = all(name, args.clone(), 500);
        assert_eq!(whole.len(), total, "{args}");
        for limit in [1, 7, 8] {
            assert_eq!(all(name, args.clone(), limit), whole, "{limit}: {args}");
        }
    }
    let first = run(&workspace, "search_files", json!({"pattern":"needle"}));
    assert_eq!(first["matches"].as_array().unwrap().len(), 100);
    assert_eq!(first["total_matches"], 184);
    assert_eq!(first["total_files"], 23);
    assert_eq!(first["next_offset"], 100);
    let listed = run(&workspace, "glob_files", json!({"pattern":"*","limit":5}));
    assert_eq!(listed["total"], 23);
    let past = run(
        &workspace,
        "search_files",
        json!({"pattern":"needle","offset":500}),
    );
    assert!(paths(&past).is_empty());
    assert!(past["note"].as_str().unwrap().contains("184"), "{past}");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_page_of_results_is_shown_whole_however_long_its_entries() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let text: String = (0..600)
        .map(|line| format!("{line} {}\n", "找到这一行\"\\".repeat(20)))
        .collect();
    fs::write(root.join("long.txt"), text).unwrap();
    let mut folder = root.clone();
    for _ in 0..3 {
        folder.push("长长的文件夹名".repeat(5));
    }
    fs::create_dir_all(&folder).unwrap();
    for file in 0..220 {
        fs::write(folder.join(format!("{file} {}", "名".repeat(60))), "找到").unwrap();
    }
    let inner = folder.strip_prefix(&root).unwrap().to_str().unwrap();
    for (name, mut args, total) in [
        ("search_files", json!({"pattern":"找到","limit":500}), 820),
        (
            "search_files",
            json!({"pattern":"找到","limit":500,"output":"files"}),
            221,
        ),
        ("glob_files", json!({"pattern":"**/*","limit":500}), 221),
        ("list_directory", json!({"path":inner}), 220),
    ] {
        let mut seen = 0;
        loop {
            let output = workspace.execute(name, &args.to_string()).output;
            // What one answer is shown whole up to.
            assert!(janus_context::weight(&output) < 32 * 1024, "{name}");
            let page: serde_json::Value = serde_json::from_str(&output).unwrap();
            let given = page.get("matches").or(page.get("entries")).unwrap();
            seen += given.as_array().unwrap().len();
            let next = page.get("next_offset");
            match next.or_else(|| page["next_page_arguments"].get("offset")) {
                Some(next) => {
                    assert_eq!(next.as_u64().unwrap(), seen as u64, "{name}");
                    args["offset"] = next.clone();
                }
                None => break,
            }
        }
        assert_eq!(seen, total, "{name} {args}");
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_search_says_what_it_left_out_also_when_it_found_something() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    for folder in [
        "src",
        ".config",
        "node_modules/a",
        "web/node_modules",
        "docs",
    ] {
        fs::create_dir_all(root.join(folder)).unwrap();
    }
    for file in [
        "src/a.js",
        ".config/b.js",
        "node_modules/a/c.js",
        "build.js",
    ] {
        fs::write(root.join(file), "needle\n").unwrap();
    }
    fs::write(root.join("src/data.js"), b"needle\0\x01").unwrap();
    fs::write(root.join(".gitignore"), "build.js\n").unwrap();
    let get = |name, args| run(&workspace, name, args);
    let found = get("search_files", json!({"pattern":"needle","glob":"*.js"}));
    assert_eq!(paths(&found), ["src/a.js"]);
    let note = found["note"].as_str().unwrap();
    for said in [
        "1 hidden",
        ".gitignore",
        "2 dependency",
        "1 binary",
        "include_hidden",
    ] {
        assert!(note.contains(said), "{said}: {note}");
    }
    // Only what the glob asks for is missing from an answer.
    let narrow = get(
        "search_files",
        json!({"pattern":"needle","glob":"docs/*.md"}),
    );
    assert!(
        !narrow["note"].as_str().unwrap().contains("hidden"),
        "{narrow}"
    );
    let listed = get("glob_files", json!({"pattern":"src/*.js"}));
    assert!(listed.get("note").is_none(), "{listed}");
    let whole = get(
        "search_files",
        json!({"pattern":"needle","include_hidden":true}),
    );
    assert_eq!(whole["total_files"], 4, "{whole}");
    assert!(!whole["note"].as_str().unwrap().contains("include_hidden"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_repository_s_own_exclude_file_is_followed_like_its_gitignore() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    for folder in [".git/info", "src", "drafts", "vendor/lib/.git/info"] {
        fs::create_dir_all(root.join(folder)).unwrap();
    }
    fs::write(
        root.join(".git/info/exclude"),
        "drafts/\n*.local\n/top.txt\n",
    )
    .unwrap();
    fs::write(root.join(".gitignore"), "!keep.local\n").unwrap();
    // A repository inside the workspace has one of its own.
    fs::write(root.join("vendor/lib/.git/info/exclude"), "*.o\n").unwrap();
    for file in [
        "src/a.txt",
        "src/top.txt",
        "src/b.local",
        "src/keep.local",
        "src/c.o",
        "drafts/d.txt",
        "top.txt",
        "vendor/lib/e.o",
        "vendor/lib/f.txt",
    ] {
        fs::write(root.join(file), "needle\n").unwrap();
    }
    let expected = [
        "src/a.txt",
        "src/c.o",
        "src/keep.local",
        "src/top.txt",
        "vendor/lib/f.txt",
    ];
    let found = run(&workspace, "search_files", json!({"pattern":"needle"}));
    assert_eq!(paths(&found), expected, "{found}");
    let listed = run(&workspace, "glob_files", json!({"pattern":"**/*"}));
    assert_eq!(paths(&listed), expected, "{listed}");
    let mut offered = workspace.files(100);
    offered.sort();
    assert_eq!(offered, expected);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_glob_may_be_a_full_path_or_name_a_folder() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    for file in [
        "src/ui/view.rs",
        "src/ui/parts/button.rs",
        "src/main.rs",
        "app/[id]/page.tsx",
        "ui.md",
        ".github/ci.yml",
    ] {
        fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
        fs::write(root.join(file), "needle\n").unwrap();
    }
    let full = janus::paths::plain(&root);
    let full = full.display();
    let ui = ["src/ui/parts/button.rs", "src/ui/view.rs"];
    for (glob, expected) in [
        (
            format!("{full}/src/**/*.rs"),
            vec!["src/main.rs", ui[0], ui[1]],
        ),
        (format!("{full}/{{src,app}}/*.rs"), vec!["src/main.rs"]),
        ("src/ui".into(), ui.to_vec()),
        ("src/ui/".into(), ui.to_vec()),
        (format!("{full}/src/ui"), ui.to_vec()),
        // As a file's name is found anywhere, so is a folder's.
        ("parts".into(), vec![ui[0]]),
        ("app/[id]".into(), vec!["app/[id]/page.tsx"]),
        (".github".into(), vec![".github/ci.yml"]),
        ("ui.md".into(), vec!["ui.md"]),
    ] {
        let listed = run(&workspace, "glob_files", json!({"pattern":glob}));
        assert_eq!(paths(&listed), expected, "{glob}");
        let found = run(
            &workspace,
            "search_files",
            json!({"pattern":"needle","glob":glob,"output":"files"}),
        );
        assert_eq!(paths(&found), expected, "{glob}");
    }
    #[cfg(unix)]
    for glob in [r"app/\[id\]/*.tsx", r"app\[id]\*.tsx"] {
        let listed = run(&workspace, "glob_files", json!({"pattern":glob}));
        assert_eq!(paths(&listed), ["app/[id]/page.tsx"], "{glob}");
    }
    let outside = run(&workspace, "glob_files", json!({"pattern":"/etc/*.conf"}));
    assert!(
        outside["error"].as_str().unwrap().contains("/etc/*.conf"),
        "{outside}"
    );
    let missed = run(
        &workspace,
        "search_files",
        json!({"pattern":"needle","glob":"*.py"}),
    );
    assert!(
        missed["note"].as_str().unwrap().contains("*.py"),
        "no file was searched: {missed}"
    );
    fs::remove_dir_all(root).unwrap();
}

// On Windows making the files alone takes minutes.
#[cfg(unix)]
#[test]
fn every_file_of_a_large_repository_is_searched() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    for folder in 0..500 {
        let folder = root.join(format!("packages/p{folder:03}/src"));
        fs::create_dir_all(&folder).unwrap();
        for file in 0..100 {
            fs::write(folder.join(format!("f{file:02}.ts")), "export {}\n").unwrap();
        }
    }
    for (file, text) in [
        ("packages/p000/src/f00.ts", "needle\n"),
        ("packages/p250/src/f50.ts", "a\nneedle\nneedle\n"),
        ("packages/p499/src/f99.ts", "export {}\nneedle\n"),
    ] {
        fs::write(root.join(file), text).unwrap();
    }
    let started = std::time::Instant::now();
    let found = run(&workspace, "search_files", json!({"pattern":"needle"}));
    let listed = run(&workspace, "glob_files", json!({"pattern":"**/f99.ts"}));
    let took = started.elapsed();
    fs::remove_dir_all(&root).unwrap();
    assert_eq!(found["total_matches"], 4, "{found}");
    assert_eq!(found["total_files"], 3);
    assert_eq!(found["matches"][3]["path"], "packages/p499/src/f99.ts");
    assert_eq!(listed["total"], 500);
    assert!(took < std::time::Duration::from_secs(20), "{took:?}");
}
