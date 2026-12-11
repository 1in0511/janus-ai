use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};
use yaml_rust::YamlLoader;

#[derive(Clone)]
pub(crate) struct Skill {
    pub id: String,
    pub description: String,
    root: PathBuf,
}
impl Skill {
    pub(crate) fn read(path: &Path) -> Result<Self, String> {
        let root = path
            .parent()
            .ok_or(t!("技能目录无效", "Invalid skill directory"))?
            .canonicalize()
            .map_err(|_| t!("无法读取技能目录", "Cannot read the skill directory"))?;
        let file = path
            .canonicalize()
            .map_err(|_| t!("无法读取 SKILL.md", "Cannot read SKILL.md"))?;
        if !file.starts_with(&root) {
            return Err(t!(
                "SKILL.md 不能越过技能目录",
                "SKILL.md cannot escape the skill directory"
            )
            .into());
        }
        let text = read(path, 65_536)?;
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
        let path = self
            .root
            .join(resource)
            .canonicalize()
            .map_err(|_| t!("技能资源不存在", "The skill resource does not exist"))?;
        if !path.starts_with(&self.root) {
            return Err(t!(
                "技能资源不能越过技能目录",
                "A skill resource cannot escape the skill directory"
            )
            .into());
        }
        Ok(
            json!({"skill":self.id,"directory":self.root,"path":resource,"content":read(&path,262_144)?,"executed":false}),
        )
    }
}
fn read(path: &Path, limit: u64) -> Result<String, String> {
    let meta = fs::metadata(path).map_err(|_| t!("无法读取文件", "Cannot read the file"))?;
    if !meta.is_file() || meta.len() > limit {
        return Err(tf!(
            "文件不是普通文件或超过 {limit} 字节",
            "The file is not a regular file or exceeds {limit} bytes"
        ));
    }
    fs::read_to_string(path).map_err(|_| {
        t!(
            "文件不是有效 UTF-8 文本",
            "The file is not valid UTF-8 text"
        )
        .into()
    })
}
