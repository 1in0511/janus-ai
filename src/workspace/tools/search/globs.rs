//! Globs as models write them: with `{a,b}` alternatives, as a full path, or as the name
//! of a folder for what is in it.
use crate::workspace::Workspace;
use glob::{MatchOptions, Pattern};
use std::path::Path;

const OPTIONS: MatchOptions = MatchOptions {
    case_sensitive: true,
    require_literal_separator: true,
    require_literal_leading_dot: false,
};

struct Glob {
    whole: Pattern,
    /// What is between its `/`; `None` stands for `**`, any folders or none.
    parts: Vec<Option<Pattern>>,
}

/// The files a search is about; without any glob, all of them.
#[derive(Default)]
pub(super) struct Globs(Vec<Glob>);

impl Globs {
    /// The glob `source` as each of the paths it stands for. Where it has brackets it is
    /// also read with them taken as they are, as folders like Next.js's `[id]` need.
    pub(super) fn parse(workspace: &Workspace, source: &str) -> Result<Self, String> {
        let mut globs: Vec<Glob> = Vec::new();
        let mut error = None;
        for source in alternatives(source) {
            let Some(source) = local(workspace, &source)? else {
                // The whole workspace, which leaves nothing to tell apart.
                return Ok(Self::default());
            };
            for source in [source.clone(), literal(&source)] {
                match Pattern::new(&source) {
                    Ok(whole) if globs.iter().any(|glob| glob.whole == whole) => {}
                    Ok(whole) => globs.push(Glob {
                        whole,
                        parts: parts(&source),
                    }),
                    Err(e) => error = Some(tf!("无效的 glob：{e}", "Invalid glob: {e}")),
                }
            }
            // A file is found by its name anywhere, and so is what is in a folder.
            if !source.contains(['*', '?']) {
                let anywhere = if source.contains('/') { "" } else { "**/" };
                let inside = format!("{anywhere}{}/**", literal(&source));
                globs.extend(Pattern::new(&inside).ok().map(|whole| Glob {
                    whole,
                    parts: parts(&inside),
                }));
            }
        }
        match (globs.is_empty(), error) {
            (true, Some(error)) => Err(error),
            _ => Ok(Self(globs)),
        }
    }

    /// Whether one of them names a hidden file or folder, as `.github/**/*.yml` or
    /// `**/.env*` do.
    pub(super) fn name_hidden(&self) -> bool {
        self.0.iter().any(|glob| {
            glob.whole
                .as_str()
                .split('/')
                .any(|part| part.starts_with('.') && part != "." && part != "..")
        })
    }

    /// Whether the file at `path`, relative and `/`-separated, is asked for: by its path
    /// or by its name alone.
    pub(super) fn ask_for(&self, path: &str) -> bool {
        let name = path.rsplit('/').next().unwrap_or(path);
        self.0.is_empty()
            || self.0.iter().any(|glob| {
                glob.whole.matches_with(path, OPTIONS) || glob.whole.matches_with(name, OPTIONS)
            })
    }

    /// Whether files under the folder `folder` (relative, `/`-separated) can be asked
    /// for: a glob with no `/` matches file names anywhere, and one with folders reaches
    /// only into folders its leading parts match.
    pub(super) fn reach_into(&self, folder: &str) -> bool {
        let folders: Vec<&str> = folder
            .split('/')
            .filter(|part| !part.is_empty() && *part != ".")
            .collect();
        self.0.is_empty()
            || self.0.iter().any(|glob| {
                if glob.parts.len() == 1 {
                    return true;
                }
                for (index, name) in folders.iter().enumerate() {
                    match glob.parts.get(index) {
                        Some(None) => return true,
                        // The last part names files, not folders.
                        Some(Some(part)) if index + 1 < glob.parts.len() && part.matches(name) => {}
                        _ => return false,
                    }
                }
                true
            })
    }
}

/// `source` from the workspace root or the folder searched, whether it was written so,
/// with a leading `./`, or as a full path inside the workspace; `None` for the whole of it.
fn local(workspace: &Workspace, source: &str) -> Result<Option<String>, String> {
    // Brackets need no escape here, and any other `\` stands between folders.
    let mut source = match source.contains("\\]") {
        true => source.replace("\\[", "[").replace("\\]", "]"),
        false => source.to_owned(),
    };
    source = source.replace('\\', "/");
    // `packages/*/` is folders, and stands for what is in them.
    let folder = source.ends_with('/') && source.contains(['*', '?']);
    if Path::new(&source).has_root() {
        source = workspace.inside(&source).ok_or_else(|| {
            tf!(
                "glob {source} 不在工作区里；glob 相对于工作区，例如 src/**/*.rs",
                "The glob {source} is outside the workspace; globs are relative to it, such as src/**/*.rs"
            )
        })?;
    }
    let mut rest = source.trim_end_matches('/');
    while let Some(shorter) = rest.strip_prefix("./") {
        rest = shorter;
    }
    Ok(match rest {
        "" | "." | "**" | "**/*" => None,
        rest if folder => Some(format!("{rest}/**")),
        rest => Some(rest.to_owned()),
    })
}

/// `source` with its brackets as plain characters.
fn literal(source: &str) -> String {
    source
        .chars()
        .map(|c| match c {
            '[' => "[[]".to_owned(),
            ']' => "[]]".to_owned(),
            c => c.to_string(),
        })
        .collect()
}

fn parts(source: &str) -> Vec<Option<Pattern>> {
    source
        .split('/')
        .map(|part| match part {
            "**" => None,
            part => Pattern::new(part).ok(),
        })
        .collect()
}

/// `a/{b,c}/*.{ts,tsx}` as each of the paths it stands for, at most 64.
fn alternatives(source: &str) -> Vec<String> {
    let bytes = source.as_bytes();
    let Some(open) = source.find('{') else {
        return vec![source.to_owned()];
    };
    let (mut depth, mut close, mut commas) = (0, None, Vec::new());
    for (index, &byte) in bytes.iter().enumerate().skip(open) {
        match byte {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(index);
                    break;
                }
            }
            b',' if depth == 1 => commas.push(index),
            _ => {}
        }
    }
    let Some(close) = close.filter(|_| !commas.is_empty()) else {
        return vec![source.to_owned()];
    };
    let mut bounds = vec![open];
    bounds.extend(commas);
    bounds.push(close);
    let mut out = Vec::new();
    for pair in bounds.windows(2) {
        // Spelling out more than the 64 kept would take as long as there are ways to
        // choose: a billion for `{a,b}` thirty times over.
        if out.len() >= 64 {
            break;
        }
        let choice = &source[pair[0] + 1..pair[1]];
        let spelled = format!("{}{choice}{}", &source[..open], &source[close + 1..]);
        for expanded in alternatives(&spelled) {
            if out.len() < 64 {
                out.push(expanded);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_brace_groups_are_spelled_out_no_further_than_kept() {
        let started = std::time::Instant::now();
        let pattern = "{a,b}".repeat(30);
        let spelled = alternatives(&pattern);
        assert_eq!(spelled.len(), 64);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(alternatives("x.{ts,tsx}"), ["x.ts", "x.tsx"]);
    }
}
