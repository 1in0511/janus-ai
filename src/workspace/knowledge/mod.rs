//! Repository instructions and Agent Skills. Loading text never grants tools.
mod instructions;
mod skills;
use crate::workspace::Workspace;
use janus_context::{byte_floor, fair_shares};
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

/// Most bytes the list of skills takes in the description of `load_skill`, and most
/// characters of it that say what one skill is for.
const LISTED: usize = 8 << 10;
const PURPOSE: usize = 240;

#[derive(Default)]
pub(crate) struct Knowledge {
    skills: BTreeMap<String, Skill>,
    /// What the user is told of skills and rules that are not used, or not as a whole.
    pub warnings: Vec<String>,
    /// The rules the request has been given, by file and text, and in which of its rounds.
    given: BTreeMap<[u8; 32], usize>,
    /// The round of the request, counted from 1; 0 for calls made without any.
    round: usize,
    instruction_tool: bool,
    /// Whether a skill was made since the request listed its tools.
    authored: bool,
}
impl Knowledge {
    pub(crate) fn discover(workspace: &Workspace) -> Self {
        Self::catalog(Some(workspace))
    }

    pub(crate) fn catalog(workspace: Option<&Workspace>) -> Self {
        let mut knowledge = Self::default();
        // The system text has the rules of the workspace itself.
        match workspace.map(|workspace| workspace.rules(".")) {
            Some(Ok(rules)) => {
                knowledge.instruction_tool = !rules.is_empty();
                knowledge
                    .given
                    .extend(rules.iter().map(|rules| (key(rules), 0)));
                knowledge.warn_all(instructions::warnings(&rules));
            }
            Some(Err(error)) => knowledge.warn(error),
            None => {}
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
        self.scan(&workspace.root.join(".janus/skills"), Some(&workspace.root));
        self.authored = true;
    }

    /// The model makes calls again, having read what those before them brought.
    pub(crate) fn next_round(&mut self) {
        self.round += 1;
    }

    /// The definition of `load_skill` once more, where a skill was made since the last
    /// time this was asked.
    pub(crate) fn renewed(&mut self) -> Option<Value> {
        if !std::mem::take(&mut self.authored) {
            return None;
        }
        let mut definitions = self.definitions().into_iter();
        definitions.find(|definition| definition["name"] == "load_skill")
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
                Ok(mut skill) => {
                    skill.local = boundary.is_some();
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
    pub(crate) fn warn_all(&mut self, warnings: Vec<String>) {
        warnings.into_iter().for_each(|warning| self.warn(warning));
    }
    /// The skills by name, those of the workspace first.
    pub(crate) fn skills(&self) -> Vec<&Skill> {
        let mut skills: Vec<&Skill> = self.skills.values().collect();
        skills.sort_by_key(|skill| !skill.local);
        skills
    }
    /// The skills there is room for, with a line for each: its name and what it is for.
    /// What they are for is shortened before a skill is left out.
    fn listed(&self) -> (Vec<&Skill>, String) {
        let skills = self.skills();
        let purposes: Vec<String> = skills.iter().map(|skill| skill.purpose(PURPOSE)).collect();
        let names: usize = skills.iter().map(|skill| skill.id.len() + 3).sum();
        let shares = fair_shares(
            purposes.iter().map(String::len),
            LISTED.saturating_sub(names),
        );
        let (mut shown, mut lines) = (Vec::new(), String::new());
        for ((skill, purpose), share) in skills.iter().zip(&purposes).zip(shares) {
            let line = match share.allowed {
                all if all >= share.needed => format!("\n{}: {purpose}", skill.id),
                // Too little to tell anything.
                few if few < 24 => format!("\n{}", skill.id),
                part => format!(
                    "\n{}: {}…",
                    skill.id,
                    &purpose[..byte_floor(purpose, part - 3)]
                ),
            };
            if lines.len() + line.len() > LISTED {
                break;
            }
            lines.push_str(&line);
            shown.push(*skill);
        }
        (shown, lines)
    }
    pub(crate) fn definitions(&self) -> Vec<Value> {
        let mut definitions = Vec::new();
        let skills = !self.skills.is_empty();
        if skills || self.instruction_tool {
            definitions.push(json!({"name":"load_project_instructions","description":"Read the rules (AGENTS.md) of the folders on the way to a path. They also come by themselves with the first call that works in such a folder.","parameters":{"type":"object","properties":{"path":{"type":"string"}},"required":["path"],"additionalProperties":false}}));
        }
        if skills {
            let (shown, mut lines) = self.listed();
            let left_out = self.skills.len() - shown.len();
            if left_out > 0 {
                lines.push_str(&format!("\n({left_out} more are not listed)"));
            }
            let names: Vec<&str> = shown.iter().map(|skill| skill.id.as_str()).collect();
            definitions.push(json!({
                "name": "load_skill",
                "description": format!("Load an installed skill, before the work it is for: its instructions, or with path another file in its folder. Runs no scripts and grants no tools. Skills:{lines}"),
                "parameters": {
                    "type": "object",
                    "properties": {
                        "name": {"type": "string", "enum": names},
                        "path": {"type": "string"}
                    },
                    "required": ["name"],
                    "additionalProperties": false
                }
            }));
        }
        definitions
    }
    /// The skill called `name`, or as the only one apart from case and punctuation; for
    /// any other name, an error with those like it.
    fn named(&self, name: &str) -> Result<&Skill, String> {
        if let Some(skill) = self.skills.get(name) {
            return Ok(skill);
        }
        let plain = |name: &str| -> Vec<char> {
            let letters = name.chars().filter(|c| c.is_alphanumeric());
            letters.flat_map(char::to_lowercase).collect()
        };
        let wanted = plain(name);
        let mut alike = Vec::new();
        for skill in self.skills.values() {
            let id = plain(&skill.id);
            let part = |of: &[char], in_: &[char]| {
                !of.is_empty() && in_.windows(of.len()).any(|window| window == of)
            };
            let changes = match part(&id, &wanted) || part(&wanted, &id) {
                true => usize::from(id != wanted),
                false => distance(&id, &wanted),
            };
            if changes <= id.len().max(wanted.len()) / 2 {
                alike.push((changes, skill));
            }
        }
        alike.sort_by_key(|(changes, _)| *changes);
        if let [(0, skill), rest @ ..] = &alike[..]
            && rest.first().is_none_or(|(changes, _)| *changes > 0)
        {
            return Ok(*skill);
        }
        let names = |skills: Vec<&Skill>, most: usize| {
            let ids: Vec<&str> = skills.iter().take(most).map(|skill| &*skill.id).collect();
            let more = if skills.len() > most { ", …" } else { "" };
            ids.join(", ") + more
        };
        Err(if alike.is_empty() {
            tf!(
                "没有名为 {name} 的技能，现有的技能：{}",
                "There is no skill named {name}. The skills are: {}",
                names(self.skills(), 40)
            )
        } else {
            tf!(
                "没有名为 {name} 的技能，相近的有：{}",
                "There is no skill named {name}. The closest are: {}",
                names(alike.into_iter().map(|(_, skill)| skill).collect(), 5)
            )
        })
    }
    pub(crate) fn execute(
        &mut self,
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
                let path = args.get("path").and_then(Value::as_str);
                self.named(name)?.load(path)
            })()),
            "load_project_instructions" => Some((|| {
                let mut rules = workspace.rules(args["path"].as_str().unwrap_or("."))?;
                // The system text has those of the workspace itself.
                let outer: BTreeSet<_> = workspace.rules(".")?.iter().map(key).collect();
                rules.retain(|rules| !outer.contains(&key(rules)));
                let note = match rules.is_empty() {
                    true => "No folder on the way to this path has rules of its own.",
                    false => "Besides the workspace's own rules, which the system text has.",
                };
                Ok(json!({"folder_rules": self.give(&rules), "note": note}))
            })()),
            _ => None,
        }
    }
    /// The rules of the folders a call works in that the request has not been given yet,
    /// the outer ones first. None where the model had read all there are when it made the
    /// call: those given in the same round, with another call, it had not.
    pub(crate) fn new_rules(
        &mut self,
        workspace: &Workspace,
        args: &Value,
    ) -> Result<Option<Vec<Value>>, String> {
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
        let mut rules = Vec::new();
        let mut unread = false;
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
            // Of a pattern, the folder it starts from; Windows' `\\?\` before a full path
            // is none, so it is looked at within the workspace.
            let folder = match relative.find(['*', '?']) {
                Some(at) => relative[..at]
                    .rfind(['/', '\\'])
                    .map_or(".", |end| &relative[..end]),
                None => &relative,
            };
            for found in workspace.rules(folder)? {
                let key = key(&found);
                match self.given.get(&key) {
                    Some(round) => unread |= self.round > 0 && *round == self.round,
                    None if rules.iter().any(|(known, _)| *known == key) => {}
                    None => rules.push((key, found)),
                }
            }
        }
        unread |= !rules.is_empty();
        let rules: Vec<_> = rules.into_iter().map(|(_, rules)| rules).collect();
        let rules = self.give(&rules);
        Ok(unread.then_some(rules))
    }

    /// `rules` as a tool's result carries them; from now on the request has them.
    fn give(&mut self, rules: &[instructions::Rules]) -> Vec<Value> {
        self.instruction_tool |= !rules.is_empty();
        let round = self.round;
        self.given
            .extend(rules.iter().map(|rules| (key(rules), round)));
        let (given, warnings) = instructions::with_a_result(rules);
        self.warn_all(warnings);
        given
            .into_iter()
            .map(|(folder, text)| json!({"folder": folder, "text": text}))
            .collect()
    }
}

/// What tells one folder's rules, as they read now, from any others.
fn key(rules: &instructions::Rules) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(format!("{}\n{}", rules.folder, rules.text)).into()
}

/// How many characters have to be added, taken out or replaced to make one text of the
/// other.
fn distance(a: &[char], b: &[char]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut before = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.iter().enumerate() {
            let changed = before + usize::from(x != y);
            before = row[j + 1];
            row[j + 1] = changed.min(before + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests;
