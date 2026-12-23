use super::*;
use crate::workspace::fixture;
use std::fs;

fn opened() -> (PathBuf, Workspace) {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    (root, workspace)
}

fn in_time(stop: &Stop, time: Duration) -> Until<'_> {
    Until {
        stop,
        time: Instant::now() + time,
    }
}

fn matcher(pattern: &str) -> Matcher {
    Readings::of(&json!({"pattern":pattern}))
        .unwrap()
        .expression
        .unwrap()
}

#[test]
fn searching_whole_pieces_finds_what_looking_line_by_line_does() {
    // Lines of the characters that make a match run on into the next line, some of them
    // ending as on Windows, with the last one not ended at all.
    let mut seed = 7_u64;
    let mut any = |below: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) as usize % below
    };
    let texts: Vec<String> = (0..300)
        .map(|index| {
            let mut text = String::new();
            for _ in 0..any(12) {
                for _ in 0..any(6) {
                    text.push_str(["a", "b", " ", "\t", "é", "找", "x", "."][any(8)]);
                }
                text.push_str(if any(3) == 0 { "\r\n" } else { "\n" });
            }
            if index % 2 == 0 {
                text.push('b');
            }
            text
        })
        .collect();
    let stop = Stop::default();
    let until = in_time(&stop, Duration::from_secs(600));
    for pattern in [
        r"a",
        r"\s+b",
        r"[^a]+",
        r"[^a]+b",
        r"a\s*b",
        r"^b",
        r"b$",
        r"^$",
        r"^\s*$",
        r"\ba\b",
        r".",
        r".*",
        r"\s",
        r"(a|\s)+x",
        r"\W{2}",
        r"找|é$",
    ] {
        let matcher = matcher(pattern);
        let alone = Regex::new(pattern).unwrap();
        for text in &texts {
            let mut found = Vec::new();
            assert!(matcher.each(text, &until, |hit| {
                assert!(hit.lines.start <= hit.found.start && hit.found.end <= hit.lines.end);
                found.push(&text[hit.lines]);
                true
            }));
            let expected: Vec<&str> = text.lines().filter(|line| alone.is_match(line)).collect();
            assert_eq!(found, expected, "{pattern} in {text:?}");
        }
    }
}

#[test]
fn a_long_file_is_searched_in_pieces_that_no_line_falls_between() {
    let (root, workspace) = opened();
    // Lines of uneven length, so that pieces end anywhere in one.
    let line = |number: usize| format!("{number} {}\n", "·".repeat(number % 97));
    let text: String = (1..=60_000).map(line).collect();
    assert!(text.len() > 3 * PIECE_BYTES);
    fs::write(root.join("long.log"), &text).unwrap();
    fs::write(root.join("z.txt"), "7 short\n").unwrap();
    let get = |args: Value| execute(&workspace, "search_files", &args, &Stop::default()).unwrap();
    let every = get(json!({"pattern":"^\\d+ ","output":"count"}));
    assert_eq!(
        every["matches"],
        json!([{"path":"long.log","count":60_000},{"path":"z.txt","count":1}])
    );
    let last = get(json!({"pattern":"^\\d+ ","offset":59_999}));
    assert_eq!(last["matches"][0]["line"], 60_000, "{last}");
    assert_eq!(last["matches"][1]["path"], "z.txt");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_stopped_search_ends_at_once() {
    let (root, workspace) = opened();
    for file in 0..200 {
        fs::write(root.join(format!("{file:03}.txt")), "needle\n").unwrap();
    }
    let dir = workspace.dir().unwrap();
    let stop = Stop::default();
    let until = in_time(&stop, Duration::from_secs(600));
    let walk = Walk {
        dir: &dir,
        root: Path::new(""),
        globs: &Globs::default(),
        everything: false,
        ignores: Ignores::default(),
        until: &until,
    };
    // Stopped while the tenth file is looked into: each thread ends with the one it has.
    let visited = AtomicUsize::new(0);
    let walked = walk.run(|| {
        |_: &Path, _, _: &mut Skipped| {
            if visited.fetch_add(1, Ordering::Relaxed) == 9 {
                stop.set();
            }
            Visit::Found(())
        }
    });
    let visited = visited.into_inner();
    assert!((10..60).contains(&visited), "{visited}");
    assert_eq!(walked.found.len(), visited);
    assert_eq!(walked.left.unwrap().0, 200 - visited);
    let args = json!({"pattern":"needle"});
    assert!(execute(&workspace, "search_files", &args, &stop).is_err());
    // Windows removes no folder that is still open.
    drop(dir);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_search_out_of_time_gives_what_it_has_and_says_what_is_missing() {
    let (root, workspace) = opened();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/a.txt"), "needle\n").unwrap();
    let stop = Stop::default();
    let dir = workspace.dir().unwrap();
    // No time at all: nothing is looked at.
    let until = in_time(&stop, Duration::ZERO);
    let args = json!({"pattern":"needle","path":"src"});
    let none = search(
        &workspace,
        "search_files",
        &args,
        &until,
        Ignores::default(),
    )
    .unwrap();
    assert_eq!(none["matches"], json!([]));
    assert_eq!(none["truncated"], true);
    let note = none["note"].as_str().unwrap();
    assert!(
        note.contains("1 files or folders") && note.contains("src"),
        "{note}"
    );
    // Time for one file, which is one too large to be read before the others are.
    fs::write(root.join("src/0.log"), "needle\n".repeat(200_000)).unwrap();
    let until = in_time(&stop, Duration::from_secs(600));
    let walk = Walk {
        dir: &dir,
        root: Path::new("src"),
        globs: &Globs::default(),
        everything: false,
        ignores: Ignores::default(),
        until: &until,
    };
    let order = Mutex::new(Vec::new());
    let walked = walk.run(|| {
        |path: &Path, late: bool, _: &mut Skipped| {
            order.locked().push((shown(path), late));
            match late || !path.ends_with("0.log") {
                true => Visit::Found(()),
                false => Visit::Later,
            }
        }
    });
    let order = order.into_inner().unwrap();
    assert!(order.contains(&("src/0.log".into(), true)), "{order:?}");
    assert_eq!(order.len(), 3);
    assert_eq!(walked.found.len(), 2);
    assert!(
        walked.found[0].0.ends_with("0.log"),
        "in the order of names"
    );
    // Windows removes no folder that is still open.
    drop(dir);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn what_the_user_s_git_leaves_out_everywhere_is_left_out() {
    let (root, workspace) = opened();
    let home = fixture();
    for file in ["a.txt", "b.swp", "c.bak", ".gitignore"] {
        fs::write(root.join(file), "needle\n").unwrap();
    }
    fs::write(root.join(".gitignore"), "!keep.swp\n").unwrap();
    fs::write(root.join("keep.swp"), "needle\n").unwrap();
    let stop = Stop::default();
    let until = in_time(&stop, Duration::from_secs(600));
    let listed = || {
        let args = json!({"pattern":"**/*"});
        let rules = Ignores::of_home(&home);
        let result = search(&workspace, "glob_files", &args, &until, rules).unwrap();
        result["matches"].clone()
    };
    assert_eq!(listed(), json!(["a.txt", "b.swp", "c.bak", "keep.swp"]));
    // The workspace's own rules count for more than the user's.
    fs::write(home.join("everywhere"), "*.swp\n").unwrap();
    fs::write(
        home.join(".gitconfig"),
        "[user]\n\tname = Ada\n[Core]\n\teditor = vi\n\texcludesFile = ~/everywhere # mine\n",
    )
    .unwrap();
    assert_eq!(listed(), json!(["a.txt", "c.bak", "keep.swp"]));
    let quoted = home.join("elsewhere");
    fs::write(&quoted, "*.bak\n").unwrap();
    let quoted = quoted.display().to_string().replace('\\', "\\\\");
    let settings = format!("[core] excludesfile = \"{quoted}\"\n[other]\nexcludesfile = x\n");
    fs::write(home.join(".gitconfig"), settings).unwrap();
    assert_eq!(listed(), json!(["a.txt", "b.swp", "keep.swp"]));
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(home).unwrap();
}
