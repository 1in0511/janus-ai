//! Repository instructions and Agent Skills. Loading text never grants tools.
mod instructions;
mod skills;
use crate::workspace::Workspace;
use serde_json::{Value, json};
pub(crate) use skills::Skill;
use std::collections::{BTreeMap, BTreeSet};

/// Opens `path` under `base` through `dir`, so nothing can lead outside it. cap-std
/// also refuses a link with an absolute target, even one that stays inside: such a
/// link is followed when its target is inside `base`, and the target opened through
/// `dir` in turn.
fn open_inside(
    dir: &cap_std::fs::Dir,
    base: &std::path::Path,
    path: &std::path::Path,
) -> std::io::Result<cap_std::fs::File> {
    crate::workspace::open_to_read(dir, path).or_else(|error| {
        if error.kind() == std::io::ErrorKind::NotFound
            || !dir.symlink_metadata(path).is_ok_and(|m| m.is_symlink())
        {
            return Err(error);
        }
        let inside = base.canonicalize().ok().and_then(|base| {
            let real = base.join(path).canonicalize().ok()?;
            real.strip_prefix(&base)
                .ok()
                .map(std::path::Path::to_path_buf)
        });
        match inside {
            Some(relative) => crate::workspace::open_to_read(dir, &relative),
            None => Err(error),
        }
    })
}

/// Whether opening failed because the path leads outside the directory.
fn escapes(dir: &cap_std::fs::Dir, path: &std::path::Path, error: &std::io::Error) -> bool {
    error.to_string().contains("outside of the filesystem")
        || path
            .components()
            .any(|part| part == std::path::Component::ParentDir)
        || dir.symlink_metadata(path).is_ok_and(|m| m.is_symlink())
}

#[derive(Default)]
pub(crate) struct Knowledge {
    skills: BTreeMap<String, Skill>,
    pub warnings: Vec<String>,
    scopes: BTreeSet<[u8; 32]>,
    instruction_tool: bool,
}
impl Knowledge {
    pub(crate) fn discover(workspace: &Workspace) -> Self {
        Self::catalog(Some(workspace))
    }

    pub(crate) fn catalog(workspace: Option<&Workspace>) -> Self {
        let mut knowledge = Self::default();
        if let Some(workspace) = workspace
            && let Ok(text) = workspace.project_instructions(".")
        {
            knowledge.instruction_tool = !text.is_empty();
            knowledge.scopes.insert(scope_key(&text));
        }
        let home = janus::paths::home_directory();
        if let Some(home) = home {
            for directory in [
                ".codex/skills",
                ".claude/skills",
                ".agents/skills",
                ".janus/skills",
            ] {
                knowledge.scan(&home.join(directory), None);
            }
        }
        if let Some(workspace) = workspace {
            for directory in [
                ".codex/skills",
                ".claude/skills",
                ".agents/skills",
                ".janus/skills",
            ] {
                knowledge.scan(&workspace.root.join(directory), Some(&workspace.root));
            }
        }
        knowledge
    }

    pub(crate) fn refresh_authored_skills(&mut self, workspace: &Workspace) {
        {
            self.scan(&workspace.root.join(".janus/skills"), Some(&workspace.root));
        }
    }

    fn scan(&mut self, directory: &std::path::Path, boundary: Option<&std::path::Path>) {
        let Ok(entries) = std::fs::read_dir(directory) else {
            return;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries.into_iter().take(256) {
            let path = entry.path().join("SKILL.md");
            if !path.is_file() {
                continue;
            }
            if boundary
                .is_some_and(|root| !path.canonicalize().is_ok_and(|path| path.starts_with(root)))
            {
                self.warn(tf!(
                    "{}：技能路径超出允许范围",
                    "{}: The skill path is outside the allowed scope",
                    path.display()
                ));
                continue;
            }
            match Skill::read(&path) {
                Ok(skill) => {
                    if !self.skills.contains_key(&skill.id)
                        && (self.skills.len() >= 256
                            || self
                                .skills
                                .values()
                                .map(|s| s.id.len() + s.description.len())
                                .sum::<usize>()
                                + skill.id.len()
                                + skill.description.len()
                                > 65_536)
                    {
                        self.warn(t!("技能元数据超过 256 项或 64 KiB 预算，部分技能未加载", "The skill metadata exceeds 256 entries or the 64 KiB budget; some skills were not loaded").into());
                        break;
                    }
                    self.skills.insert(skill.id.clone(), skill);
                }
                Err(error) => self.warn(format!("{}: {error}", path.display())),
            }
        }
    }
    fn warn(&mut self, warning: String) {
        if self.warnings.len() < 32 && !self.warnings.contains(&warning) {
            self.warnings.push(warning);
        }
    }
    pub(crate) fn definitions(&self) -> Vec<Value> {
        let mut definitions = Vec::new();
        let skills = !self.skills.is_empty();
        if skills || self.instruction_tool {
            definitions.push(json!({"name":"load_project_instructions","description":"Read the applicable AGENTS.md hierarchy for a path in this workspace, from outer to inner scope.","parameters":{"type":"object","properties":{"path":{"type":"string"}},"required":["path"],"additionalProperties":false}}));
        }
        if skills {
            definitions.push(json!({"name":"load_skill","description":"Activate an installed Agent Skill, or read a resource relative to its directory. Does not execute scripts or grant tools.","parameters":{"type":"object","properties":{"name":{"type":"string","enum":self.skills.keys().collect::<Vec<_>>()},"path":{"type":"string"}},"required":["name"],"additionalProperties":false}}));
        }
        definitions
    }
    pub(crate) fn execute(
        &self,
        workspace: &Workspace,
        name: &str,
        args: &Value,
    ) -> Option<Result<Value, String>> {
        if ["load_skill", "load_project_instructions"].contains(&name)
            && !self.definitions().iter().any(|d| d["name"] == name)
        {
            return Some(Err(t!(
                "工具未安装或已停用",
                "The tool is not installed or is disabled"
            )
            .into()));
        }
        match name {
            "load_skill" => Some((|| {
                let name = args["name"]
                    .as_str()
                    .ok_or(t!("缺少技能名称", "Missing skill name"))?;
                let skill = self.skills.get(name).ok_or(t!(
                    "技能未安装或已停用",
                    "The skill is not installed or is disabled"
                ))?;
                skill.load(args.get("path").and_then(Value::as_str))
            })()),
            "load_project_instructions" => Some(
                workspace
                    .project_instructions(args["path"].as_str().unwrap_or("."))
                    .map(|text| json!({"instructions":text})),
            ),
            _ => None,
        }
    }
    pub(crate) fn scope(
        &mut self,
        workspace: &Workspace,
        args: &Value,
    ) -> Result<Option<Value>, String> {
        // apply_patch names its files in its edits.
        let edited = args["edits"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|edit| edit["path"].as_str());
        let named = [
            "path",
            "directory",
            "working_directory",
            "cwd",
            "source",
            "destination",
        ]
        .into_iter()
        .filter_map(|key| args[key].as_str());
        for path in named.chain(edited) {
            let relative = if std::path::Path::new(path).has_root() {
                // As the tools take it: inside the workspace, or not at all.
                let Some(relative) = workspace.inside(path) else {
                    continue;
                };
                relative
            } else {
                path.to_owned()
            };
            // A pattern names no one folder; Windows' `\\?\` before a full path is
            // none, so it is looked at within the workspace.
            if relative.contains(['*', '?', '[', '{']) {
                continue;
            }
            let text = workspace.project_instructions(&relative)?;
            if !text.is_empty() && self.scopes.insert(scope_key(&text)) {
                self.instruction_tool = true;
                return Ok(Some(
                    json!({"status":"instructions_loaded","action_performed":false,"instructions":text,"next_action":"Review these scoped instructions, then invoke the intended tool again. No action has been performed yet."}),
                ));
            }
        }
        Ok(None)
    }
}
fn scope_key(text: &str) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes()).into()
}

#[cfg(test)]
mod tests;
