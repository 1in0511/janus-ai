//! What Git leaves out of the workspace's repository (build output, dependencies, caches),
//! so searches skip it the way `git grep` would: what the `.gitignore` files of the root
//! and of the folders below it say, each for what is under its own folder, what a
//! repository's `.git/info/exclude` says, and what the user's own Git settings do.
//! Patterns follow Git's rules for the common cases: `!` takes a path back, a trailing
//! `/` means directories only, and a `/` elsewhere anchors the pattern to the folder of
//! its file.
use cap_std::fs::Dir;
use glob::{MatchOptions, Pattern};
use std::{
    io::Read,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

/// Rules past this many bytes of a file are not read.
const MAX_BYTES: u64 = 64 * 1024;

/// Git ignores case where the file system does, as on macOS and Windows by default.
const OPTIONS: MatchOptions = MatchOptions {
    case_sensitive: !cfg!(any(target_os = "macos", target_os = "windows")),
    require_literal_separator: true,
    require_literal_leading_dot: false,
};

struct Rule {
    pattern: Pattern,
    negated: bool,
    directories_only: bool,
    /// Matched against the whole relative path rather than the name alone.
    anchored: bool,
}

/// The rules that apply in a folder, the weakest first, each file's with the folder it is
/// for: `/`-separated from the workspace root, empty for the root.
#[derive(Clone, Default)]
pub(super) struct Ignores(Arc<Vec<(String, Arc<Ignored>)>>);

impl Ignores {
    /// What the user's Git leaves out in every repository.
    pub(super) fn of_user() -> Self {
        // Tests find their files whatever the developer's own Git leaves out.
        let home = janus::paths::home_directory().filter(|_| !cfg!(test));
        home.map(|home| Self::of_home(&home)).unwrap_or_default()
    }

    /// The file that `core.excludesFile` names in the Git settings in `home`, or the one
    /// Git reads where they name none.
    pub(super) fn of_home(home: &Path) -> Self {
        let settings = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        // Git reads the XDG file first, so `~/.gitconfig` wins.
        let named = [settings.join("git/config"), home.join(".gitconfig")]
            .iter()
            .filter_map(|file| excludes_file(&read_outside(file)?))
            .next_back();
        let file = match named {
            Some(name) => match name.strip_prefix("~/") {
                Some(name) => home.join(name),
                None => PathBuf::from(name),
            },
            None => settings.join("git/ignore"),
        };
        let rules = match file.is_absolute() {
            true => read_outside(&file),
            false => None,
        };
        let rules = rules.map(|text| (String::new(), Arc::new(Ignored::parse(&text))));
        Self(Arc::new(rules.into_iter().collect()))
    }

    /// These and those of the folders above `path`, the workspace root included: what
    /// applies to `path` itself, before its own rules are added by `within`.
    pub(super) fn above(self, dir: &Dir, path: &Path) -> Self {
        let parts: Vec<_> = path
            .components()
            .filter(|part| matches!(part, Component::Normal(_)))
            .collect();
        let Some((_, folders)) = parts.split_last() else {
            return self;
        };
        let mut folder = PathBuf::new();
        let mut ignores = self.within(dir, &folder);
        for part in folders {
            folder.push(part);
            ignores = ignores.within(dir, &folder);
        }
        ignores
    }

    /// These and those of the folder `path`, if it has any: what applies to the entries
    /// in it. A repository's own exclude file counts less than its `.gitignore`.
    pub(super) fn within(&self, dir: &Dir, path: &Path) -> Self {
        let own: Vec<_> = [".git/info/exclude", ".gitignore"]
            .iter()
            .filter_map(|name| Ignored::load(dir, &path.join(name)))
            .collect();
        if own.is_empty() {
            return self.clone();
        }
        let mut all = (*self.0).clone();
        all.extend(
            own.into_iter()
                .map(|rules| (relative(path), Arc::new(rules))),
        );
        Self(Arc::new(all))
    }

    /// Whether the entry at `path` (from the workspace root, `/`-separated) is left out.
    /// The last rule that matches decides, a deeper file's after the root's, as in Git.
    pub(super) fn ignores(&self, path: &str, is_dir: bool) -> bool {
        let mut ignored = false;
        for (folder, rules) in self.0.iter() {
            let inside = if folder.is_empty() {
                Some(path)
            } else {
                path.strip_prefix(folder.as_str())
                    .and_then(|rest| rest.strip_prefix('/'))
            };
            if let Some(verdict) = inside.and_then(|inside| rules.verdict(inside, is_dir)) {
                ignored = verdict;
            }
        }
        ignored
    }
}

/// `path` as `Ignores` keeps it: `/`-separated, without `.` parts.
fn relative(path: &Path) -> String {
    path.components()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(name.to_string_lossy()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

#[derive(Default)]
pub(super) struct Ignored {
    rules: Vec<Rule>,
}

/// The start of a file of rules or settings as text; none when it is no file.
fn read(file: cap_std::fs::File) -> Option<String> {
    let mut bytes = Vec::new();
    file.metadata().ok().filter(|metadata| metadata.is_file())?;
    file.take(MAX_BYTES).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// The same for one of the user's own files, wherever it is.
fn read_outside(path: &Path) -> Option<String> {
    let file = crate::workspace::open_any_to_read(path).ok()?;
    read(cap_std::fs::File::from_std(file))
}

/// The value of `core.excludesFile` in a file of Git settings, the last if there are more.
fn excludes_file(settings: &str) -> Option<String> {
    let (mut within, mut found) = (false, None);
    for line in settings.lines() {
        let mut line = line.trim();
        if let Some(section) = line.strip_prefix('[') {
            let (name, rest) = section.split_once(']').unwrap_or((section, ""));
            within = name.trim().eq_ignore_ascii_case("core");
            line = rest.trim_start();
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if !within || !key.trim().eq_ignore_ascii_case("excludesfile") {
            continue;
        }
        let (mut path, mut quoted) = (String::new(), false);
        let mut characters = value.trim().chars();
        while let Some(character) = characters.next() {
            match character {
                '"' => quoted = !quoted,
                '\\' => path.extend(characters.next()),
                '#' | ';' if !quoted => break,
                other => path.push(other),
            }
        }
        found = Some(path.trim_end().to_owned());
    }
    found
}

impl Ignored {
    /// The rules of the file at `file`; none when there is none, or it has none.
    fn load(dir: &Dir, file: &Path) -> Option<Self> {
        let text = read(crate::workspace::open_to_read(dir, file).ok()?)?;
        Some(Self::parse(&text)).filter(|ignored| !ignored.rules.is_empty())
    }

    fn parse(text: &str) -> Self {
        let rules = text
            .lines()
            .filter_map(|line| {
                // Spaces at the end are dropped, unless the first of them is escaped by a
                // backslash that is not itself escaped.
                let trimmed = line.trim_end();
                let backslashes = trimmed.bytes().rev().take_while(|&b| b == b'\\').count();
                let line = if backslashes % 2 == 1 && line[trimmed.len()..].starts_with(' ') {
                    &line[..trimmed.len() + 1]
                } else {
                    trimmed
                };
                if line.is_empty() || line.starts_with('#') {
                    return None;
                }
                // `\!` and `\#` start a name with those characters; `glob_of` drops the
                // backslash, as it does before any other character.
                let (negated, line) = match line.strip_prefix('!') {
                    Some(rest) => (true, rest),
                    None => (false, line),
                };
                let (directories_only, line) = match line.strip_suffix('/') {
                    Some(rest) => (true, rest),
                    None => (false, line),
                };
                let leading = line.starts_with('/');
                let line = line.strip_prefix('/').unwrap_or(line);
                let (line, anchored) = match line.strip_prefix("**/") {
                    // `**/name` matches the name at any depth, as a bare name does.
                    Some(rest) if !rest.contains('/') => (rest, false),
                    _ => (line, leading || line.contains('/')),
                };
                Some(Rule {
                    pattern: Pattern::new(&glob_of(line)).ok()?,
                    negated,
                    directories_only,
                    anchored,
                })
            })
            .collect();
        Self { rules }
    }

    /// Whether the entry at `relative` (from this file's folder, `/`-separated) is left
    /// out, if one of the rules says: the last that matches decides, as in Git.
    fn verdict(&self, relative: &str, is_dir: bool) -> Option<bool> {
        let name = relative.rsplit('/').next().unwrap_or(relative);
        let mut verdict = None;
        for rule in &self.rules {
            if rule.directories_only && !is_dir {
                continue;
            }
            let target = if rule.anchored { relative } else { name };
            if rule.pattern.matches_with(target, OPTIONS) {
                verdict = Some(!rule.negated);
            }
        }
        verdict
    }

    #[cfg(test)]
    fn ignores(&self, relative: &str, is_dir: bool) -> bool {
        self.verdict(relative, is_dir).unwrap_or(false)
    }
}

/// A gitignore pattern in `glob`'s terms: `\x` escapes become `[x]`, `[^…]` is
/// `[!…]`, and `**` that is not a whole path segment is `*`, as Git reads them.
fn glob_of(pattern: &str) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::with_capacity(pattern.len());
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' if i + 1 < chars.len() => {
                let c = chars[i + 1];
                if matches!(c, '*' | '?' | '[' | ']') {
                    out.extend(['[', c, ']']);
                } else {
                    out.push(c);
                }
                i += 2;
            }
            '[' if chars.get(i + 1) == Some(&'^') => {
                out.push_str("[!");
                i += 2;
            }
            '*' => {
                let stars = chars[i..].iter().take_while(|&&c| c == '*').count();
                let end = i + stars;
                let whole = stars > 1
                    && (i == 0 || chars[i - 1] == '/')
                    && (end == chars.len() || chars[end] == '/');
                out.push_str(if whole { "**" } else { "*" });
                i = end;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_gitignore_patterns_are_followed() {
        let ignored = Ignored::parse(
            "# build output\n\
             dist/\n\
             /coverage\n\
             *.log\n\
             !keep.log\n\
             docs/generated/\n\
             **/__pycache__\n\
             \n\
             /*.tmp\n",
        );
        let check = |path: &str, dir: bool| ignored.ignores(path, dir);
        assert!(check("dist", true) && check("web/dist", true));
        assert!(
            !check("dist", false),
            "a file named like a directory rule stays"
        );
        assert!(check("coverage", true) && !check("src/coverage", true));
        assert!(check("server.log", false) && check("a/b/server.log", false));
        assert!(!check("keep.log", false));
        assert!(check("docs/generated", true) && !check("other/docs/generated", true));
        assert!(check("pkg/__pycache__", true));
        assert!(check("x.tmp", false) && !check("sub/x.tmp", false));
        assert!(!check("src/main.rs", false));
        // A whitelist: everything at the top is left out except what is taken back.
        let whitelist = Ignored::parse("/*\n!src/\n!Cargo.toml\n");
        assert!(whitelist.ignores("README.md", false));
        assert!(!whitelist.ignores("src", true) && !whitelist.ignores("Cargo.toml", false));
        assert!(!whitelist.ignores("src/lib.rs", false));
    }

    #[test]
    fn git_pattern_syntax_beyond_glob_is_understood() {
        let ignored = Ignored::parse("build**\n[^a].txt\nlit\\*eral\nspace\\ \nfoo/**/bar\n");
        let check = |path: &str| ignored.ignores(path, false);
        assert!(check("build") && check("builds") && check("sub/build-cache"));
        assert!(check("b.txt") && !check("a.txt"));
        assert!(check("lit*eral") && !check("litXeral"));
        assert!(check("space ") && !check("space"));
        assert!(check("foo/x/y/bar") && check("foo/bar"));
        // An escaped star is a star, and an escaped backslash leaves the spaces after it
        // to be dropped; odd spaces after a backslash do not break reading.
        let literal = Ignored::parse("\\*.txt\nback\\\\ \nodd\\\u{3000}\n\\#hash\n");
        assert!(literal.ignores("*.txt", false) && !literal.ignores("a.txt", false));
        assert!(literal.ignores("back\\", false) && !literal.ignores("back\\ ", false));
        assert!(literal.ignores("#hash", false));
        // Where the file system ignores case, so does Git by default.
        let folded = Ignored::parse("Build/\n");
        assert_eq!(
            folded.ignores("build", true),
            cfg!(any(target_os = "macos", target_os = "windows"))
        );
    }
}
