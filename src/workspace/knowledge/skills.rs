use cap_std::{ambient_authority, fs::Dir};
use serde_json::{Value, json};
use std::{
    io::Read as _,
    path::{Path, PathBuf},
};
use yaml_rust::YamlLoader;

/// Whether YAML text has an alias, a reference back to an anchored value; text that
/// does not parse is refused for that elsewhere.
pub(super) fn refers_back(text: &str) -> bool {
    struct Aliases(bool);
    impl yaml_rust::parser::EventReceiver for Aliases {
        fn on_event(&mut self, event: yaml_rust::Event) {
            self.0 |= matches!(event, yaml_rust::Event::Alias(_));
        }
    }
    let mut aliases = Aliases(false);
    let _ = yaml_rust::parser::Parser::new(text.chars()).load(&mut aliases, true);
    aliases.0
}

#[derive(Clone)]
pub(crate) struct Skill {
    pub id: String,
    pub description: String,
    /// Whether it lies in the workspace, not in a folder of the user's.
    pub local: bool,
    pub root: PathBuf,
}
impl Skill {
    /// What the skill is for, on one line of about `most` characters.
    pub(super) fn purpose(&self, most: usize) -> String {
        let words: Vec<&str> = self.description.split_whitespace().collect();
        opening(&words.join(" "), most)
    }
    pub(crate) fn read(path: &Path) -> Result<Self, String> {
        let root = path
            .parent()
            .ok_or(t!("技能目录无效", "Invalid skill directory"))?
            .canonicalize()
            .map_err(|_| t!("无法读取技能目录", "Cannot read the skill directory"))?;
        let text = read(&root, Path::new("SKILL.md"), 65_536).map_err(|error| {
            if error == Read::Escapes {
                t!(
                    "SKILL.md 不能越过技能目录",
                    "SKILL.md cannot escape the skill directory"
                )
                .into()
            } else {
                error.message()
            }
        })?;
        let front = text
            .strip_prefix("---\n")
            .or_else(|| text.strip_prefix("---\r\n"))
            .ok_or(t!(
                "SKILL.md 缺少 YAML frontmatter",
                "SKILL.md is missing YAML frontmatter"
            ))?;
        let end = front
            .split_inclusive('\n')
            .scan(0, |offset, line| {
                let at = *offset;
                *offset += line.len();
                Some((at, line.trim_end_matches(['\r', '\n'])))
            })
            .find(|(_, line)| *line == "---")
            .map(|(at, _)| at)
            .ok_or(t!(
                "技能 frontmatter 未结束",
                "The skill frontmatter is not terminated"
            ))?;
        if end > 16_384 {
            return Err(t!("技能元数据超过 16 KiB", "The skill metadata exceeds 16 KiB").into());
        }
        // yaml-rust copies an anchored value for each alias to it, so a few hundred bytes of
        // aliases to aliases, in a repository's skill, would grow into gigabytes.
        if refers_back(&front[..end]) {
            return Err(t!(
                "技能元数据不能使用 YAML 锚点引用",
                "The skill metadata can't use YAML aliases"
            )
            .into());
        }
        let metadata = YamlLoader::load_from_str(&front[..end]).map_err(|_| {
            t!(
                "技能元数据不是有效 YAML",
                "The skill metadata is not valid YAML"
            )
        })?;
        if metadata.len() != 1 {
            return Err(t!(
                "技能元数据必须是单个 YAML 文档",
                "The skill metadata must be a single YAML document"
            )
            .into());
        }
        let name = metadata[0]["name"]
            .as_str()
            .ok_or(t!("技能缺少 name", "The skill is missing name"))?;
        let description = metadata[0]["description"].as_str().ok_or(t!(
            "技能缺少 description",
            "The skill is missing description"
        ))?;
        Self::validate_metadata(name, description)?;
        if root.file_name().and_then(|n| n.to_str()) != Some(name) {
            return Err(t!(
                "技能 name 必须与目录名称相同",
                "The skill name must match its directory name"
            )
            .into());
        }
        Ok(Self {
            id: name.into(),
            description: description.into(),
            local: false,
            root,
        })
    }
    pub(crate) fn validate_metadata(name: &str, description: &str) -> Result<(), String> {
        if name.is_empty()
            || name.chars().count() > 64
            || name.starts_with('-')
            || name.ends_with('-')
            || name.contains("--")
            || !name
                .chars()
                .all(|c| c == '-' || c.is_alphanumeric() && !c.is_uppercase())
            || description.trim().is_empty()
            || description.chars().count() > 1024
        {
            return Err(t!(
                "技能名称或描述不符合 Agent Skills 规范",
                "The skill name or description does not follow the Agent Skills specification"
            )
            .into());
        }
        Ok(())
    }
    pub(crate) fn load(&self, resource: Option<&str>) -> Result<Value, String> {
        let resource = resource.unwrap_or("SKILL.md");
        if Path::new(resource).is_absolute() {
            return Err(t!(
                "技能资源必须使用相对路径",
                "Skill resources must use relative paths"
            )
            .into());
        }
        let content =
            read(&self.root, Path::new(resource), 262_144).map_err(|error| match error {
                Read::Missing => t!("技能资源不存在", "The skill resource does not exist").into(),
                Read::Escapes => t!(
                    "技能资源不能越过技能目录",
                    "A skill resource cannot escape the skill directory"
                )
                .into(),
                error => error.message(),
            })?;
        Ok(
            json!({"skill":self.id,"directory":self.root,"path":resource,"content":content,"executed":false}),
        )
    }
}
/// The start of a text longer than `most` characters: the whole sentences and lines that
/// fit, where they take up most of that, or else its words, marked as cut.
pub(crate) fn opening(text: &str, most: usize) -> String {
    let Some((room, _)) = text.char_indices().nth(most) else {
        return text.to_owned();
    };
    let start = &text[..room];
    let ends = |&(at, c): &(usize, char)| match c {
        '。' | '！' | '？' | '\n' => true,
        '.' | '!' | '?' => {
            let abbreviated = ["e.g", "i.e", "etc", "vs"];
            let abbreviated = abbreviated.iter().any(|word| text[..at].ends_with(word));
            text[at + 1..].starts_with(char::is_whitespace) && !abbreviated
        }
        _ => false,
    };
    match start.char_indices().rfind(ends) {
        Some((at, end)) if at >= room / 2 => text[..at + end.len_utf8()].trim_end().to_owned(),
        _ => {
            let word = start.rfind(char::is_whitespace);
            let word = word.filter(|&at| at >= room / 2);
            format!("{}…", start[..word.unwrap_or(room)].trim_end())
        }
    }
}

#[derive(PartialEq)]
enum Read {
    Missing,
    Escapes,
    Unreadable,
    TooLarge(u64),
    NotText,
}
impl Read {
    fn message(&self) -> String {
        match self {
            Read::TooLarge(limit) => tf!(
                "文件不是普通文件或超过 {limit} 字节",
                "The file is not a regular file or exceeds {limit} bytes"
            ),
            Read::NotText => t!(
                "文件不是有效 UTF-8 文本",
                "The file is not valid UTF-8 text"
            )
            .into(),
            _ => t!("无法读取文件", "Cannot read the file").into(),
        }
    }
}

/// Reads a file below `root` through the directory handle, so neither `..` nor
/// a link (even one swapped in after a check) can lead outside the directory.
fn read(root: &Path, path: &Path, limit: u64) -> Result<String, Read> {
    let dir = Dir::open_ambient_dir(root, ambient_authority()).map_err(|_| Read::Unreadable)?;
    let file = match super::open_inside(&dir, root, path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(Read::Missing);
        }
        Err(error) => {
            return Err(if super::escapes(&dir, path, &error) {
                Read::Escapes
            } else {
                Read::Unreadable
            });
        }
    };
    let meta = file.metadata().map_err(|_| Read::Unreadable)?;
    if !meta.is_file() || meta.len() > limit {
        return Err(Read::TooLarge(limit));
    }
    let mut text = String::new();
    file.take(limit + 1)
        .read_to_string(&mut text)
        .map_err(|_| Read::NotText)?;
    if text.len() as u64 > limit {
        return Err(Read::TooLarge(limit));
    }
    Ok(text)
}
