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
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(outside).unwrap();
}
