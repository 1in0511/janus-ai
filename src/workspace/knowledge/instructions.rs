use crate::workspace::Workspace;
use cap_std::{ambient_authority, fs::Dir};
use janus::paths::plain;
use janus_context::{byte_floor, fair_shares, head, weight};
use std::{io::Read, path::Path};

/// Most bytes the system text takes of one file of rules, and of all of them.
const LIMIT: usize = 65_536;
const BUDGET: usize = 131_072;
/// Most of a file that is read, of which no more than its start is given.
const READ: usize = 1 << 20;
/// What the rules of folders that come with a tool's result may weigh together. A page
/// of results weighs up to 24 KiB, and with more than this beside it the model would see
/// only the ends of both.
const RESULT_WEIGHT: usize = 12 << 10;

/// The rules a folder holds for all that lies below it.
pub(super) struct Rules {
    /// The folder as the tools name it, or in full where it is outside the workspace.
    pub folder: String,
    /// The file as the tools name it, where they can read it.
    file: Option<String>,
    /// The file in full, as the user finds it.
    shown: String,
    pub text: String,
    /// The size of the file in bytes.
    size: u64,
}

impl Rules {
    /// The rules as far as `start` goes, which is their text or its beginning, and where
    /// the rest is.
    fn up_to(&self, start: &str) -> String {
        if start.len() == self.text.len() {
            return self.text.clone();
        }
        let whole = start.rfind('\n').map_or(0, |at| at + 1);
        let lines = start[..whole].matches('\n').count();
        let kept = if whole > 0 { &start[..whole] } else { start };
        let rest = match &self.file {
            Some(file) if whole > 0 => format!(
                "only the first {lines} lines of {file} fit; read_file shows the rest from line {} on",
                lines + 1
            ),
            Some(file) => format!("only the start of {file} fits; read_file shows all of it"),
            None => format!("only the start of {} fits", self.shown),
        };
        format!("{}\n[Cut here: {rest}.]", kept.trim_end())
    }

    /// What the user is told of a file of which the model gets no more than `most` bytes.
    fn too_long(&self, most: usize) -> String {
        tf!(
            "{} 有 {} KiB，模型只会得到开头的 {} KiB；请精简它，或把细节移到模型需要时再读的文件里",
            "{} is {} KiB long, and the model gets only its first {} KiB; shorten it, or move details to files the model reads when it needs them",
            self.shown,
            self.size.div_ceil(1024),
            most / 1024
        )
    }
}

/// How many bytes of each of `rules` the system text takes: short files whole, and what
/// they leave shared by the long ones.
fn shares(rules: &[Rules]) -> Vec<usize> {
    let sizes = rules.iter().map(|rules| rules.text.len().min(LIMIT));
    let shares = fair_shares(sizes, BUDGET).into_iter();
    shares.map(|share| share.allowed).collect()
}

/// What the user is told of the rules that are too long for the system text.
pub(super) fn warnings(rules: &[Rules]) -> Vec<String> {
    let shares = rules.iter().zip(shares(rules));
    shares
        .filter(|(rules, most)| *most < rules.text.len())
        .map(|(rules, most)| rules.too_long(most))
        .collect()
}

/// The folder and the text of each of `rules` as they come with a tool's result, and what
/// the user is told of those too long for one.
pub(super) fn with_a_result(rules: &[Rules]) -> (Vec<(String, String)>, Vec<String>) {
    let sizes = rules.iter().map(|rules| weight(&rules.text));
    let (mut given, mut warnings) = (Vec::new(), Vec::new());
    for (rules, share) in rules.iter().zip(fair_shares(sizes, RESULT_WEIGHT)) {
        let start = head(&rules.text, share.allowed);
        if start.len() < rules.text.len() {
            warnings.push(rules.too_long(start.len()));
        }
        given.push((rules.folder.clone(), rules.up_to(start)));
    }
    (given, warnings)
}

impl Workspace {
    /// The rules that apply at `path`, as one text: the user's own first, those of the
    /// innermost folder last.
    pub(crate) fn project_instructions(&self, path: &str) -> Result<String, String> {
        let rules = self.rules(path)?;
        let mut text = String::new();
        for (rules, most) in rules.iter().zip(shares(&rules)) {
            let folder = Path::new(&rules.shown).parent().unwrap_or(Path::new(""));
            text.push_str(&format!(
                "\nInstructions from {} (scope: {} and its descendants):\n{}\n",
                rules.shown,
                folder.display(),
                rules.up_to(&rules.text[..byte_floor(&rules.text, most)])
            ));
        }
        Ok(text)
    }

    /// The rules that apply at `path`, one for each folder that has some, in the order of
    /// `project_instructions`.
    pub(super) fn rules(&self, path: &str) -> Result<Vec<Rules>, String> {
        let target = self.resolve(path, true)?;
        let directory = if target.is_dir() {
            target.as_path()
        } else {
            target.parent().ok_or(t!("路径无效", "Invalid path"))?
        };
        let root = self
            .root
            .ancestors()
            .find(|p| p.join(".git").exists())
            .unwrap_or(&self.root);
        let mut directories: Vec<_> = directory
            .ancestors()
            .take_while(|p| p.starts_with(root))
            .collect();
        directories.reverse();
        let mut rules = Vec::new();
        // The user's own rules in `~/.janus` may be a link to anywhere, as to the
        // AGENTS.md another agent reads; a project's stay within their folder.
        if let Some(home) = janus::paths::home_directory() {
            rules.extend(read(&home.join(".janus"), None, true)?);
        }
        for directory in directories {
            let folder = directory.strip_prefix(&self.root).ok().map(|folder| {
                let parts = folder.components().map(|part| part.as_os_str());
                let parts: Vec<_> = parts.map(|part| part.to_string_lossy()).collect();
                parts.join("/")
            });
            rules.extend(read(directory, folder, false)?);
        }
        Ok(rules)
    }
}

/// The rules in `directory`, which is `folder` to the tools where it is in the workspace.
fn read(directory: &Path, folder: Option<String>, anywhere: bool) -> Result<Option<Rules>, String> {
    // Open the files through the directory so a link swapped in after a check
    // cannot lead outside it: cap-std refuses any path that escapes the directory.
    let Ok(dir) = Dir::open_ambient_dir(directory, ambient_authority()) else {
        return Ok(None);
    };
    // A project kept for Claude Code has its rules in CLAUDE.md, read where there is no
    // AGENTS.md, as Codex and opencode do.
    let names = ["AGENTS.override.md", "AGENTS.md", "CLAUDE.md"];
    for name in names
        .into_iter()
        .filter(|name| !anywhere || name.starts_with("AGENTS"))
    {
        // Rules that cannot be read stop the request rather than be left out, so
        // the user is told which file it is.
        let shown = plain(directory).join(name).display().to_string();
        let unreadable = || -> String { tf!("无法读取 {}", "Cannot read {}", shown) };
        let opened = if anywhere {
            crate::workspace::open_any_to_read(&directory.join(name))
                .map(cap_std::fs::File::from_std)
        } else {
            super::open_inside(&dir, directory, Path::new(name))
        };
        let file = match opened {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) if !anywhere && super::escapes(&dir, Path::new(name), &error) => {
                return Err(tf!(
                    "{} 是指向 {} 以外的符号链接，不会读取；请把规则复制到这里，或放进 ~/.janus/AGENTS.md",
                    "{} is a symbolic link out of {}, which is not read; copy the rules here, or put them in ~/.janus/AGENTS.md",
                    shown,
                    plain(directory).display()
                ));
            }
            Err(_) => return Err(unreadable()),
        };
        let metadata = file.metadata().map_err(|_| unreadable())?;
        if !metadata.is_file() {
            continue;
        }
        let mut bytes = Vec::new();
        file.take(READ as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| unreadable())?;
        if bytes.len() > READ {
            // Between two characters: in UTF-16 each is two bytes or four, and in what
            // else is read a line break is never part of another.
            let utf16 = bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]);
            let line = bytes[..READ].iter().rposition(|&byte| byte == b'\n');
            bytes.truncate(line.filter(|_| !utf16).map_or(READ, |at| at + 1));
        }
        // Windows PowerShell 5 writes `>` as UTF-16, and Set-Content in the system's
        // code page, GBK on Chinese Windows.
        let content = match String::from_utf8(bytes) {
            Ok(content) => content,
            Err(error) => crate::platform::encoding::decode(error.as_bytes())
                .map(|(content, _)| content)
                .ok_or_else(|| {
                    tf!(
                        "{} 不是可读的文本，请另存为 UTF-8",
                        "{} is not readable text; save it as UTF-8",
                        shown
                    )
                })?,
        };
        // An empty file says nothing that a call would have to wait for.
        if content.trim_start_matches('\u{feff}').trim().is_empty() {
            continue;
        }
        let file = folder.as_deref().map(|folder| match folder {
            "" => name.to_owned(),
            folder => format!("{folder}/{name}"),
        });
        return Ok(Some(Rules {
            folder: match folder {
                Some(folder) if folder.is_empty() => ".".into(),
                Some(folder) => folder,
                None => plain(directory).display().to_string(),
            },
            file,
            shown,
            text: content.trim_start_matches('\u{feff}').to_owned(),
            size: metadata.len(),
        }));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_saved_by_windows_tools_are_read_and_an_unreadable_file_is_named() {
        let root = crate::workspace::fixture();
        // `"…" > AGENTS.md` in Windows PowerShell 5 writes UTF-16 with its mark.
        let mut utf16 = vec![0xff, 0xfe];
        utf16.extend("Use tabs.".encode_utf16().flat_map(u16::to_le_bytes));
        std::fs::write(root.join("AGENTS.md"), utf16).unwrap();
        let workspace = Workspace::open(&root).unwrap();
        let rules = workspace.project_instructions(".").unwrap();
        assert!(rules.contains("Use tabs."), "{rules}");
        std::fs::write(root.join("AGENTS.md"), [0x80, 0x00, 0x81, 0xff, 0x00]).unwrap();
        let error = workspace.project_instructions(".").unwrap_err();
        assert!(
            error.contains(&plain(&root).join("AGENTS.md").display().to_string()),
            "{error}"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_user_s_own_rules_may_link_anywhere() {
        let home = crate::workspace::fixture();
        let elsewhere = crate::workspace::fixture();
        std::fs::write(elsewhere.join("AGENTS.md"), "Shared rule").unwrap();
        std::os::unix::fs::symlink(elsewhere.join("AGENTS.md"), home.join("AGENTS.md")).unwrap();
        let rules = read(&home, None, true).unwrap().unwrap();
        assert!(rules.text.contains("Shared rule"), "{}", rules.text);
        // A project's link out of its folder is still refused, and named.
        let error = read(&home, None, false).err().unwrap();
        assert!(
            error.contains(&home.join("AGENTS.md").display().to_string()),
            "{error}"
        );
        std::fs::remove_dir_all(home).unwrap();
        std::fs::remove_dir_all(elsewhere).unwrap();
    }

    #[test]
    fn rules_too_long_to_send_are_cut_at_a_line_and_say_where_they_go_on() {
        let root = crate::workspace::fixture();
        std::fs::create_dir(root.join("src")).unwrap();
        let long = |name: &str, lines: usize| -> String {
            let line = |line| format!("{name} rule {line}: 保持简单，不要引入新的依赖。\n");
            (1..=lines).map(line).collect()
        };
        std::fs::write(root.join("AGENTS.md"), long("Root", 2_000)).unwrap();
        // Longer than what is read of a file.
        std::fs::write(root.join("src/CLAUDE.md"), long("Source", 30_000)).unwrap();
        let workspace = Workspace::open(&root).unwrap();
        let text = workspace.project_instructions("src").unwrap();
        assert!(text.len() < BUDGET + 2_048, "{}", text.len());
        assert!(text.contains("Root rule 1:") && !text.contains("Root rule 2000:"));
        assert!(text.contains("Source rule 1:") && !text.contains("Source rule 30000:"));
        // The first line left out is the one the note names.
        for (name, file) in [("Root", "AGENTS.md"), ("Source", "src/CLAUDE.md")] {
            let cut = text
                .lines()
                .find(|line| line.starts_with("[Cut here") && line.contains(&format!("of {file} ")))
                .unwrap();
            let number = |after: &str| -> usize {
                let digits = cut.split_once(after).unwrap().1;
                digits.split(' ').next().unwrap().parse().unwrap()
            };
            let next = number("from line ");
            assert_eq!(next, number("the first ") + 1);
            assert!(
                text.contains(&format!("{name} rule {}:", next - 1)),
                "{cut}"
            );
            assert!(!text.contains(&format!("{name} rule {next}:")), "{cut}");
        }
        // A line of its own that is too long is cut where it is.
        std::fs::write(root.join("AGENTS.md"), "长".repeat(40_000)).unwrap();
        let text = workspace.project_instructions(".").unwrap();
        assert!(text.contains("only the start of AGENTS.md fits"));
        assert!(text.len() < LIMIT + 1_024);
        std::fs::remove_dir_all(root).unwrap();
    }
}
