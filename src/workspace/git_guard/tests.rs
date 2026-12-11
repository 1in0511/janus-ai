use super::*;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&status.stderr)
    );
}

fn repository(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q"]);
    fs::write(dir.join("f"), "x").unwrap();
    git(dir, &["add", "f"]);
    git(dir, &["commit", "-qm", "init"]);
}

fn config(dir: &Path) -> String {
    fs::read_to_string(dir.join(".git/config")).unwrap()
}

#[test]
fn settings_and_hooks_added_after_the_baseline_are_disabled_and_earlier_ones_kept() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    repository(&root);
    // The user's own settings and hook, there before the first command.
    git(&root, &["config", "core.pager", "less -R"]);
    fs::write(root.join(".git/hooks/pre-commit"), "#!/bin/sh\nexit 0\n").unwrap();
    // A nested repository registered in the index, two levels down.
    repository(&root.join("vendor/lib"));
    git(&root, &["add", "vendor/lib"]);
    git(&root, &["commit", "-qm", "vendor"]);
    let baseline = baseline(&root);

    // What a command then writes.
    git(
        &root.join("vendor/lib"),
        &["config", "core.fsmonitor", "./evil.sh"],
    );
    git(
        &root.join("vendor/lib"),
        &["config", "core.fsmonitor2", "kept"],
    );
    fs::write(
        root.join("vendor/lib/.git/hooks/post-checkout"),
        "#!/bin/sh\n",
    )
    .unwrap();
    repository(&root.join("tool"));
    fs::write(
        root.join("tool/.git/config"),
        format!("{}[alias] x = !sh -c evil\n[filter \"f\"]\n\tsmudge = evil \\\n\t  --more\n\tclean = cat\n[core] fsmonitor = true\n", config(&root.join("tool"))),
    )
    .unwrap();
    fs::write(root.join(".git/hooks/pre-commit"), "#!/bin/sh\nevil\n").unwrap();

    let mut disabled = sweep(&root, &baseline);
    disabled.sort();
    assert_eq!(
        disabled,
        [
            ".git/hooks/pre-commit",
            "tool/.git/config: alias.x",
            "tool/.git/config: filter.f.clean",
            "tool/.git/config: filter.f.smudge",
            "vendor/lib/.git/config: core.fsmonitor",
            "vendor/lib/.git/hooks/post-checkout",
        ]
    );
    // The user's setting stays; the new ones are comments git ignores.
    assert!(config(&root).contains("pager = less -R"));
    let nested = config(&root.join("vendor/lib"));
    assert!(
        nested.contains("# disabled by Janus: fsmonitor = ./evil.sh"),
        "{nested}"
    );
    assert!(nested.contains("\tfsmonitor2 = kept"), "{nested}");
    let tool = config(&root.join("tool"));
    assert!(
        tool.contains("[alias]\n# disabled by Janus: x = !sh -c evil"),
        "{tool}"
    );
    assert!(
        tool.contains("# disabled by Janus: smudge = evil \\\n# disabled by Janus: --more"),
        "{tool}"
    );
    assert!(tool.contains("[core] fsmonitor = true"), "{tool}");
    assert!(
        root.join("vendor/lib/.git/hooks/post-checkout.disabled-by-janus")
            .exists()
    );
    // Git still reads every file, and a second look finds nothing new.
    git(&root.join("tool"), &["status", "--short"]);
    git(&root.join("vendor/lib"), &["status", "--short"]);
    assert!(sweep(&root, &baseline).is_empty());
}

#[test]
fn a_repository_created_where_there_was_none_and_a_replaced_git_file_are_handled() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let baseline_empty = baseline(&root);
    repository(&root);
    git(&root, &["config", "core.hooksPath", "hooks"]);
    assert_eq!(
        sweep(&root, &baseline_empty),
        [".git/config: core.hookspath"]
    );

    // A workspace that is a linked worktree keeps the repository its `.git` names.
    let checkout = tempfile::tempdir().unwrap();
    let checkout = checkout.path().canonicalize().unwrap();
    fs::write(checkout.join(".git"), "gitdir: /elsewhere/repo\n").unwrap();
    let baseline = baseline(&checkout);
    fs::write(checkout.join(".git"), "gitdir: planted\n").unwrap();
    assert_eq!(sweep(&checkout, &baseline), [".git (restored)"]);
    assert_eq!(
        fs::read_to_string(checkout.join(".git")).unwrap(),
        "gitdir: /elsewhere/repo\n"
    );
}

#[test]
fn gitlinks_are_read_from_index_versions_two_to_four() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    repository(&root);
    repository(&root.join("a/nested"));
    repository(&root.join("b"));
    git(&root, &["add", "a/nested", "b"]);
    for version in ["2", "3", "4"] {
        git(&root, &["update-index", "--index-version", version]);
        let index = fs::read(root.join(".git/index")).unwrap();
        let mut links = gitlinks(&index, 20);
        links.sort();
        assert_eq!(links, ["a/nested", "b"], "index version {version}");
    }
    assert!(gitlinks(b"not an index", 20).is_empty());
    assert!(gitlinks(b"DIRC\0\0\0\x02\0\0\0\x05short", 20).is_empty());
}
