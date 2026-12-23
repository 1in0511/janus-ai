use super::*;
use janus_context::INLINE_BYTES;
use std::fs;

#[test]
fn skills_load_yaml_metadata_progressively_and_confine_resources() {
    let root = crate::workspace::fixture();
    let skill = root.join(".agents/skills/sample-skill");
    fs::create_dir_all(skill.join("references")).unwrap();
    fs::write(skill.join("SKILL.md"),"---\nname: sample-skill\ndescription: >\n  A useful skill\n  with folded metadata.\nmetadata:\n  author: test\n---\nPRIVATE BODY MARKER\n").unwrap();
    fs::write(skill.join("references/guide.md"), "Reference text").unwrap();
    fs::write(root.join("secret.txt"), "outside").unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let mut knowledge = Knowledge::discover(&workspace);
    let offered = json!(knowledge.definitions()).to_string();
    assert!(offered.contains("load_skill") && !offered.contains("PRIVATE BODY MARKER"));
    // With what the skill is for, on one line however it was written.
    let told = "sample-skill: A useful skill with folded metadata.";
    assert!(offered.contains(told), "{offered}");
    let mut load = |path: &str| {
        knowledge
            .execute(
                &workspace,
                "load_skill",
                &json!({"name":"sample-skill","path":path}),
            )
            .unwrap()
    };
    assert!(
        load("SKILL.md").unwrap()["content"]
            .as_str()
            .unwrap()
            .contains("PRIVATE BODY MARKER")
    );
    assert_eq!(
        load("references/guide.md").unwrap()["content"],
        "Reference text"
    );
    assert!(load("../../../secret.txt").is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("secret.txt"), skill.join("escape.md")).unwrap();
        assert!(load("escape.md").is_err());
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_skill_whose_metadata_refers_back_to_itself_is_refused_without_growing() {
    let root = crate::workspace::fixture();
    let skill = root.join(".claude/skills/laughs");
    fs::create_dir_all(&skill).unwrap();
    // Nine levels of nine aliases each would copy 9^9 values.
    let mut front = String::from("name: laughs\ndescription: Fine.\na: &a [l,l,l,l,l,l,l,l,l]\n");
    let names = ["a", "b", "c", "d", "e", "f", "g", "h", "i"];
    for pair in names.windows(2) {
        let (before, name) = (pair[0], pair[1]);
        let refs = vec![format!("*{before}"); 9].join(",");
        front.push_str(&format!("{name}: &{name} [{refs}]\n"));
    }
    fs::write(skill.join("SKILL.md"), format!("---\n{front}---\nBody\n")).unwrap();
    let started = std::time::Instant::now();
    let error = Skill::read(&skill.join("SKILL.md")).err().unwrap();
    assert!(error.contains("锚点"), "{error}");
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    // An anchor alone, with nothing referring back to it, is still fine.
    fs::write(
        skill.join("SKILL.md"),
        "---\nname: laughs\ndescription: &d Fine.\n---\nBody\n",
    )
    .unwrap();
    assert_eq!(
        Skill::read(&skill.join("SKILL.md")).unwrap().description,
        "Fine."
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn agents_instructions_follow_scope_and_local_override_precedence() {
    let root = crate::workspace::fixture();
    fs::create_dir_all(root.join("src/nested")).unwrap();
    fs::write(root.join("AGENTS.md"), "OUTER RULE").unwrap();
    fs::write(root.join("src/AGENTS.md"), "SHADOWED RULE").unwrap();
    fs::write(root.join("src/AGENTS.override.md"), "INNER RULE").unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let rules = workspace.project_instructions("src/nested").unwrap();
    assert!(rules.find("OUTER RULE").unwrap() < rules.find("INNER RULE").unwrap());
    assert!(!rules.contains("SHADOWED RULE"));
    assert!(
        !workspace
            .project_instructions(".")
            .unwrap()
            .contains("INNER RULE")
    );
    assert!(workspace.project_instructions("../escape").is_err());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn claude_md_is_read_where_a_folder_has_no_agents_md() {
    let root = crate::workspace::fixture();
    fs::create_dir_all(root.join("app")).unwrap();
    fs::write(root.join("CLAUDE.md"), "CLAUDE ONLY RULE").unwrap();
    fs::write(root.join("app/AGENTS.md"), "AGENTS RULE").unwrap();
    fs::write(root.join("app/CLAUDE.md"), "SHADOWED CLAUDE RULE").unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let rules = workspace.project_instructions("app").unwrap();
    assert!(rules.find("CLAUDE ONLY RULE").unwrap() < rules.find("AGENTS RULE").unwrap());
    assert!(!rules.contains("SHADOWED CLAUDE RULE"), "{rules}");
    fs::remove_dir_all(root).unwrap();
}

fn skill(root: &std::path::Path, name: &str, description: &str) {
    let folder = root.join(".janus/skills").join(name);
    fs::create_dir_all(&folder).unwrap();
    let text = format!("---\nname: {name}\ndescription: {description:?}\n---\nBody of {name}\n");
    fs::write(folder.join("SKILL.md"), text).unwrap();
}

/// The description of `load_skill`, and the names it takes.
fn offered(knowledge: &Knowledge) -> (String, Vec<String>) {
    let definitions = knowledge.definitions();
    let tool = definitions
        .iter()
        .find(|tool| tool["name"] == "load_skill")
        .unwrap();
    let names = &tool["parameters"]["properties"]["name"]["enum"];
    (
        tool["description"].as_str().unwrap().to_owned(),
        serde_json::from_value(names.clone()).unwrap(),
    )
}

#[test]
fn skills_are_listed_with_what_they_are_for_within_a_budget() {
    let root = crate::workspace::fixture();
    let when = "Use when the user asks for a changelog.";
    skill(
        &root,
        "release-notes",
        &format!("Writes release notes. {when}"),
    );
    let long = format!(
        "Checks a contract. {when} {}",
        "It knows a lot. ".repeat(50)
    );
    skill(&root, "contracts", &long);
    let workspace = Workspace::open(&root).unwrap();
    let (description, names) = offered(&Knowledge::discover(&workspace));
    assert_eq!(names, ["contracts", "release-notes"]);
    let line = |name: &str| {
        let start = format!("{name}: ");
        let line = description
            .lines()
            .find_map(|line| line.strip_prefix(&start));
        line.unwrap().to_owned()
    };
    assert_eq!(
        line("release-notes"),
        format!("Writes release notes. {when}")
    );
    // Of a long one, whole sentences from its start.
    let contracts = line("contracts");
    assert!(contracts.starts_with(&format!("Checks a contract. {when} It knows")));
    assert!(contracts.ends_with("a lot.") && contracts.chars().count() <= 240);

    // Many skills: each says less before any is left out.
    for number in 0..150 {
        let what = format!("{}, number {number}", "条款审核和合同起草".repeat(12));
        skill(&root, &format!("skill-number-{number:03}"), &what);
    }
    let (description, names) = offered(&Knowledge::discover(&workspace));
    assert!(description.len() < 8 * 1024 + 300, "{}", description.len());
    assert_eq!(names.len(), 152);
    assert!(
        description.contains("\nskill-number-149: 条款"),
        "{description}"
    );
    // Too many even by name: how many are missing is said, and they still load.
    for number in 0..100 {
        let name = format!("{}{number:03}", "a-long-name-".repeat(5));
        skill(&root, &name, "A skill");
    }
    let mut knowledge = Knowledge::discover(&workspace);
    let (description, names) = offered(&knowledge);
    let missing = 252 - names.len();
    assert!(missing > 0 && description.contains(&format!("({missing} more are not listed)")));
    assert!(description.len() < 8 * 1024 + 300, "{}", description.len());
    let last = json!({"name": "skill-number-149"});
    let loaded = knowledge.execute(&workspace, "load_skill", &last).unwrap();
    assert!(
        loaded
            .unwrap()
            .to_string()
            .contains("Body of skill-number-149")
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_skill_asked_for_by_another_name_is_found_or_those_like_it_are_named() {
    let root = crate::workspace::fixture();
    for name in ["docx", "doc-review", "release-notes", "spreadsheets"] {
        skill(&root, name, "A skill");
    }
    let workspace = Workspace::open(&root).unwrap();
    let mut knowledge = Knowledge::discover(&workspace);
    let mut load = |name: &str| {
        let args = json!({ "name": name });
        let loaded = knowledge.execute(&workspace, "load_skill", &args).unwrap();
        loaded.map(|skill| skill["skill"].as_str().unwrap().to_owned())
    };
    assert_eq!(load("Release_Notes").unwrap(), "release-notes");
    let error = load("release-note").unwrap_err();
    assert!(error.contains("相近的有：release-notes"), "{error}");
    let error = load("doc").unwrap_err();
    assert!(
        error.contains("doc-review") && error.contains("docx"),
        "{error}"
    );
    assert!(!error.contains("spreadsheets"), "{error}");
    // Nothing like it: what there is.
    let error = load("kubernetes").unwrap_err();
    assert!(
        error.contains("docx, release-notes, spreadsheets"),
        "{error}"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn what_keeps_skills_and_rules_from_being_used_is_told() {
    let root = crate::workspace::fixture();
    skill(&root, "good", "Works");
    let broken = root.join(".claude/skills/broken");
    fs::create_dir_all(&broken).unwrap();
    fs::write(broken.join("SKILL.md"), "no metadata").unwrap();
    fs::write(root.join("AGENTS.md"), "Keep it short.\n".repeat(6_000)).unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let knowledge = Knowledge::discover(&workspace);
    let names: Vec<_> = knowledge.skills().iter().map(|skill| &*skill.id).collect();
    assert_eq!(names, ["good"]);
    let told = knowledge.warnings.join("\n");
    assert!(
        told.contains("broken") && told.contains("frontmatter"),
        "{told}"
    );
    assert!(
        told.contains("AGENTS.md") && told.contains("88 KiB"),
        "{told}"
    );
    // Rules that cannot be read stop a request, and are told here as well.
    fs::write(root.join("AGENTS.md"), [0x80, 0x00, 0x81, 0xff, 0x00]).unwrap();
    let told = Knowledge::discover(&workspace).warnings.join("\n");
    assert!(told.contains("AGENTS.md"), "{told}");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_call_gets_the_rules_of_its_folders_once_and_never_those_it_has() {
    let root = crate::workspace::fixture();
    fs::create_dir_all(root.join("src/ui/[id]")).unwrap();
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join("AGENTS.md"), "OUTER RULE").unwrap();
    fs::write(root.join("src/AGENTS.md"), "SOURCE RULE").unwrap();
    fs::write(root.join("src/ui/CLAUDE.md"), "UI RULE").unwrap();
    fs::write(root.join("docs/AGENTS.md"), "DOCS RULE").unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let given = |knowledge: &mut Knowledge, args: Value| {
        let rules = knowledge.new_rules(&workspace, &args).unwrap();
        rules
            .iter()
            .flatten()
            .map(|rules| format!("{} {}", rules["folder"], rules["text"]).replace('"', ""))
            .collect::<Vec<_>>()
    };
    let mut knowledge = Knowledge::discover(&workspace);
    assert!(given(&mut knowledge, json!({"path": "main.rs"})).is_empty());
    let new = json!({"path": "src/new.rs"});
    assert_eq!(given(&mut knowledge, new.clone()), ["src SOURCE RULE"]);
    assert!(given(&mut knowledge, new).is_empty());
    let page = json!({"path": "src/ui/[id]/page.rs"});
    assert_eq!(given(&mut knowledge, page), ["src/ui UI RULE"]);
    // An empty file has none, and does not hide the one read where it is missing.
    fs::create_dir_all(root.join("empty/not")).unwrap();
    fs::write(root.join("empty/AGENTS.md"), "\n").unwrap();
    fs::write(root.join("empty/not/AGENTS.md"), "").unwrap();
    fs::write(root.join("empty/not/CLAUDE.md"), "OTHER RULE").unwrap();
    let other = json!({"path": "empty/not/new.rs"});
    assert_eq!(given(&mut knowledge, other), ["empty/not OTHER RULE"]);
    // Given within a round, they are unread for the other calls of it.
    fs::write(root.join("docs/AGENTS.md"), "").unwrap();
    let mut rounds = Knowledge::discover(&workspace);
    rounds.next_round();
    let unread = |rounds: &mut Knowledge, path: &str| {
        let rules = rounds.new_rules(&workspace, &json!({ "path": path }));
        rules.unwrap().map(|rules| rules.len())
    };
    assert_eq!(unread(&mut rounds, "main.rs"), None);
    assert_eq!(unread(&mut rounds, "src/new.rs"), Some(1));
    assert_eq!(unread(&mut rounds, "src/other.rs"), Some(0));
    assert_eq!(unread(&mut rounds, "docs/a.md"), None);
    rounds.next_round();
    assert_eq!(unread(&mut rounds, "src/new.rs"), None);
    fs::write(root.join("docs/AGENTS.md"), "DOCS RULE").unwrap();
    // Rules that changed since are given again.
    fs::write(root.join("src/AGENTS.md"), "SOURCE RULE 2").unwrap();
    let edits =
        json!({"edits": [{"path": "docs/a.md"}, {"path": "src/a.rs"}, {"path": "src/b.rs"}]});
    assert_eq!(
        given(&mut knowledge, edits),
        ["docs DOCS RULE", "src SOURCE RULE 2"]
    );
    // A path given in full, as the workspace's location is told or as the shell sees
    // it, is in the same scope, and a pattern in that of the folder it starts from.
    let shown = workspace.root.join("src/new.rs").display().to_string();
    for path in [shown.as_str(), "/workspace/src/new.rs", "src/*.rs"] {
        let mut knowledge = Knowledge::discover(&workspace);
        let rules = given(&mut knowledge, json!({ "path": path }));
        assert_eq!(rules, ["src SOURCE RULE 2"], "{path}");
    }
    // Asked for, they are read once more, without those of the workspace itself.
    let args = json!({"path": "src/ui"});
    let read = knowledge
        .execute(&workspace, "load_project_instructions", &args)
        .unwrap()
        .unwrap();
    assert_eq!(read["folder_rules"].as_array().unwrap().len(), 2, "{read}");
    assert!(!read.to_string().contains("OUTER RULE"), "{read}");
    // Rules that cannot be read are not passed over: nothing is done without them.
    fs::write(root.join("docs/AGENTS.md"), [0x80, 0x00, 0x81, 0xff, 0x00]).unwrap();
    let error = knowledge.new_rules(&workspace, &json!({"path": "docs/a.md"}));
    assert!(error.unwrap_err().contains("AGENTS.md"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn long_rules_leave_room_for_the_result_they_come_with() {
    let root = crate::workspace::fixture();
    fs::create_dir_all(root.join("src/ui")).unwrap();
    let rules = |name: &str| -> String {
        let line = |line| format!("{name} rule {line}: 每个组件一个文件，不要写内联样式。\n");
        (1..=2_000).map(line).collect()
    };
    fs::write(root.join("src/AGENTS.md"), rules("Source")).unwrap();
    fs::write(root.join("src/ui/AGENTS.md"), rules("UI")).unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let mut knowledge = Knowledge::discover(&workspace);
    let args = json!({"path": "src/ui/button.rs"});
    let given = knowledge.new_rules(&workspace, &args).unwrap().unwrap();
    let weight = janus_context::weight(&json!(given).to_string());
    // A frame keeps the shape of a result up to a quarter over its share, and a page of
    // one weighs 24 KiB.
    let left = INLINE_BYTES * 5 / 4 - 24 * 1024;
    assert!((left / 2..left).contains(&weight), "{weight}");
    for (rules, file) in given.iter().zip(["src/AGENTS.md", "src/ui/AGENTS.md"]) {
        let text = rules["text"].as_str().unwrap();
        let note = text.lines().last().unwrap();
        assert!(text.contains(" rule 20: 每个"), "{text}");
        assert!(note.contains(file) && note.contains("read_file"), "{note}");
        let place =
            janus::paths::plain(&root.join(file.replace('/', std::path::MAIN_SEPARATOR_STR)));
        let told = |warning: &String| warning.starts_with(&place.display().to_string());
        assert!(knowledge.warnings.iter().any(told), "{file}");
    }
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn project_skill_links_cannot_read_external_metadata_or_bodies() {
    let root = crate::workspace::fixture();
    let outside = crate::workspace::fixture();
    fs::create_dir(outside.join("external-skill")).unwrap();
    let external = outside.join("external-skill/SKILL.md");
    fs::write(
        &external,
        "---\nname: external-skill\ndescription: external-secret-marker\n---\nexternal body",
    )
    .unwrap();
    let skills = root.join(".agents/skills");
    fs::create_dir_all(&skills).unwrap();
    std::os::unix::fs::symlink(
        outside.join("external-skill"),
        skills.join("external-skill"),
    )
    .unwrap();
    fs::create_dir(skills.join("file-link")).unwrap();
    std::os::unix::fs::symlink(external, skills.join("file-link/SKILL.md")).unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let mut knowledge = Knowledge::discover(&workspace);
    assert!(
        !json!(knowledge.definitions())
            .to_string()
            .contains("external-secret-marker")
    );
    assert!(
        knowledge
            .execute(&workspace, "load_skill", &json!({"name":"external-skill"}))
            .unwrap()
            .is_err()
    );
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(outside).unwrap();
}

#[cfg(unix)]
#[test]
fn agents_instructions_follow_links_inside_their_scope_and_refuse_links_out_of_it() {
    let root = crate::workspace::fixture();
    let outside = crate::workspace::fixture();
    fs::write(outside.join("rules.md"), "OUTSIDE SECRET").unwrap();
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join("docs/rules.md"), "SHARED RULE").unwrap();
    std::os::unix::fs::symlink("docs/rules.md", root.join("AGENTS.md")).unwrap();
    let workspace = Workspace::open(&root).unwrap();
    assert!(
        workspace
            .project_instructions(".")
            .unwrap()
            .contains("SHARED RULE")
    );
    fs::create_dir(root.join("src")).unwrap();
    std::os::unix::fs::symlink(outside.join("rules.md"), root.join("src/AGENTS.md")).unwrap();
    let error = workspace.project_instructions("src").unwrap_err();
    assert!(error.contains("AGENTS.md"), "{error}");
    assert!(!error.contains("OUTSIDE SECRET"));
    // A link written with an absolute target, as `ln -s "$PWD/CLAUDE.md"` makes, is
    // followed while the target stays inside.
    fs::create_dir(root.join("app")).unwrap();
    fs::write(root.join("app/CLAUDE.md"), "APP RULE").unwrap();
    let real = root.canonicalize().unwrap().join("app/CLAUDE.md");
    std::os::unix::fs::symlink(&real, root.join("app/AGENTS.md")).unwrap();
    assert!(
        workspace
            .project_instructions("app")
            .unwrap()
            .contains("APP RULE")
    );
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(outside).unwrap();
}

#[test]
fn yaml_that_refers_back_to_an_anchor_is_told_apart() {
    assert!(skills::refers_back("a: &a 1\nb: *a\n"));
    assert!(skills::refers_back("a: &a [x]\nb: [*a, *a]\n"));
    assert!(!skills::refers_back("a: &a 1\nb: 2\n"));
    assert!(!skills::refers_back(
        "description: Uses * and & in R&D *notes*\n"
    ));
}
