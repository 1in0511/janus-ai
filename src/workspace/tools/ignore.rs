//! The workspace's own `.gitignore`, so searches skip what the project leaves out of
//! its repository (build output, dependencies, caches) the way `git grep` would. Only
//! the root file is read; patterns follow Git's rules for the common cases: `!` takes a
//! path back, a trailing `/` means directories only, and a `/` elsewhere anchors the
//! pattern to the workspace root.
use cap_std::fs::Dir;
use glob::{MatchOptions, Pattern};
use std::io::Read;

/// A `.gitignore` larger than this is not read.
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

#[derive(Default)]
pub(super) struct Ignored {
    rules: Vec<Rule>,
}

impl Ignored {
    /// The rules of the `.gitignore` at the root of `dir`; none when there is none.
    pub(super) fn load(dir: &Dir) -> Self {
        let mut text = String::new();
        let read = dir
            .open(".gitignore")
            .ok()
            .filter(|file| file.metadata().is_ok_and(|m| m.is_file()))
            .map(|file| file.take(MAX_BYTES).read_to_string(&mut text));
        match read {
            Some(Ok(_)) => Self::parse(&text),
            _ => Self::default(),
        }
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

    /// Whether the entry at `relative` (from the workspace root, `/`-separated) is
    /// left out. The last rule that matches decides, as in Git.
    pub(super) fn ignores(&self, relative: &str, is_dir: bool) -> bool {
        let name = relative.rsplit('/').next().unwrap_or(relative);
        let mut ignored = false;
        for rule in &self.rules {
            if rule.directories_only && !is_dir {
                continue;
            }
            let target = if rule.anchored { relative } else { name };
            if rule.pattern.matches_with(target, OPTIONS) {
                ignored = !rule.negated;
            }
        }
        ignored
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
