use super::*;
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
    let knowledge = Knowledge::discover(&workspace);
    assert!(
        knowledge
            .definitions()
            .iter()
            .any(|d| d["name"] == "load_skill")
    );
    assert!(
        !json!(knowledge.definitions())
            .to_string()
            .contains("PRIVATE BODY MARKER")
    );
    let load = |path: &str| {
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

#[test]
fn nested_instructions_pause_an_action_and_invalid_rules_do_not_get_ignored() {
    let root = crate::workspace::fixture();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/AGENTS.md"), "NESTED RULE").unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let mut knowledge = Knowledge::discover(&workspace);
    let args = json!({"path":"src/new.rs"});
    let loaded = knowledge.scope(&workspace, &args).unwrap().unwrap();
    assert_eq!(loaded["action_performed"], false);
    assert!(
        loaded["instructions"]
            .as_str()
            .unwrap()
            .contains("NESTED RULE")
    );
    assert!(knowledge.scope(&workspace, &args).unwrap().is_none());
    // A path given in full, as the workspace's location is told or as the shell sees
    // it, is in the same scope.
    let shown = workspace
        .root
        .join("src")
        .join("new.rs")
        .display()
        .to_string();
    for path in [shown.as_str(), "/workspace/src/new.rs"] {
        let mut knowledge = Knowledge::discover(&workspace);
        let loaded = knowledge
            .scope(&workspace, &json!({"path":path}))
            .unwrap()
            .expect(path);
        assert!(loaded["instructions"].to_string().contains("NESTED RULE"));
    }
    fs::write(root.join("src/AGENTS.md"), "x".repeat(65_537)).unwrap();
    assert!(knowledge.scope(&workspace, &args).is_err());
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn a_scoped_host_operation_returns_instructions_before_writing() {
    let root = crate::workspace::fixture();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/AGENTS.md"), "Read before writing").unwrap();
    let session = crate::agent::SessionTools::new(Workspace::open(&root).unwrap());
    session.prepare().await.unwrap();
    let args = r#"{"path":"src/new.txt","content":"written"}"#;
    let result = session.execute("write_file", args, None, |_| {}).await;
    assert_eq!(
        serde_json::from_str::<Value>(&result.output).unwrap()["action_performed"],
        false
    );
    assert!(!root.join("src/new.txt").exists());
    let result = session.execute("write_file", args, None, |_| {}).await;
    assert!(
        serde_json::from_str::<Value>(&result.output)
            .unwrap()
            .get("error")
            .is_none(),
        "{}",
        result.output
    );
    assert_eq!(
        fs::read_to_string(root.join("src/new.txt")).unwrap(),
        "written"
    );
    session.shutdown();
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
    let knowledge = Knowledge::discover(&workspace);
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
