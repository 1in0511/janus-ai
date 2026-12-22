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
    let bad = get("search_files", json!({"pattern":"(","regex":true}));
    assert!(bad.get("error").is_some());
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
    assert!(found.get("note").is_none());
    // Nothing found, but something ignored: the result says where it did not look.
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
    // A pattern over two lines can never match: the model is told why.
    let lines = get(json!({"pattern":"needle = 1;\nint"}));
    assert!(
        lines["note"].as_str().unwrap().contains("line by line"),
        "{lines}"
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

#[test]
fn a_regular_expression_written_without_regex_is_searched_as_one_when_nothing_matches() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    fs::write(
        root.join("main.rs"),
        "fn main() {}\nfn run(x: u8) {}\nlet a = b || c;\n",
    )
    .unwrap();
    let get = |args: serde_json::Value| -> serde_json::Value {
        serde_json::from_str(&workspace.execute("search_files", &args.to_string()).output).unwrap()
    };
    let found = get(json!({"pattern":"fn main|fn run"}));
    assert_eq!(found["matches"].as_array().unwrap().len(), 2, "{found}");
    assert!(found["note"].as_str().unwrap().contains("regex: true"));
    // Text that is there as written is found as written, with no note.
    let found = get(json!({"pattern":"b || c"}));
    assert_eq!(found["matches"].as_array().unwrap().len(), 1, "{found}");
    assert!(found["note"].is_null(), "{found}");
    // One that as an expression matches an empty line, and so every line, is not tried.
    let found = get(json!({"pattern":"x || y"}));
    assert!(found["matches"].as_array().unwrap().is_empty(), "{found}");
    let _ = fs::remove_dir_all(root);
}
