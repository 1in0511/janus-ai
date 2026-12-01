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
            .ok_or("技能目录无效")?
            .canonicalize()
            .map_err(|_| "无法读取技能目录")?;
        let file = path.canonicalize().map_err(|_| "无法读取 SKILL.md")?;
        if !file.starts_with(&root) {
            return Err("SKILL.md 不能越过技能目录".into());
        }
        let text = read(path, 65_536)?;
        let front = text
            .strip_prefix("---\n")
            .or_else(|| text.strip_prefix("---\r\n"))
            .ok_or("SKILL.md 缺少 YAML frontmatter")?;
        let end = front
            .split_inclusive('\n')
            .scan(0, |offset, line| {
                let at = *offset;
                *offset += line.len();
                Some((at, line.trim_end_matches(['\r', '\n'])))
            })
            .find(|(_, line)| *line == "---")
            .map(|(at, _)| at)
            .ok_or("技能 frontmatter 未结束")?;
        if end > 16_384 {
            return Err("技能元数据超过 16 KiB".into());
        }
        let metadata =
            YamlLoader::load_from_str(&front[..end]).map_err(|_| "技能元数据不是有效 YAML")?;
        if metadata.len() != 1 {
            return Err("技能元数据必须是单个 YAML 文档".into());
        }
        let name = metadata[0]["name"].as_str().ok_or("技能缺少 name")?;
        let description = metadata[0]["description"]
            .as_str()
            .ok_or("技能缺少 description")?;
        Self::validate_metadata(name, description)?;
        if root.file_name().and_then(|n| n.to_str()) != Some(name) {
            return Err("技能 name 必须与目录名称相同".into());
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
            return Err("技能名称或描述不符合 Agent Skills 规范".into());
        }
        Ok(())
    }
    pub(crate) fn load(&self, resource: Option<&str>) -> Result<Value, String> {
        let resource = resource.unwrap_or("SKILL.md");
        if Path::new(resource).is_absolute() {
            return Err("技能资源必须使用相对路径".into());
        }
        let path = self
            .root
            .join(resource)
            .canonicalize()
            .map_err(|_| "技能资源不存在")?;
        if !path.starts_with(&self.root) {
            return Err("技能资源不能越过技能目录".into());
        }
        Ok(
            json!({"skill":self.id,"directory":self.root,"path":resource,"content":read(&path,262_144)?,"executed":false}),
        )
    }
}
fn read(path: &Path, limit: u64) -> Result<String, String> {
    let meta = fs::metadata(path).map_err(|_| "无法读取文件")?;
    if !meta.is_file() || meta.len() > limit {
        return Err(format!("文件不是普通文件或超过 {limit} 字节"));
    }
    fs::read_to_string(path).map_err(|_| "文件不是有效 UTF-8 文本".into())
}
