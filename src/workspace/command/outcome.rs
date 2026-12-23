//! What a command's exit code and messages mean where they do not say so themselves: a
//! search that found nothing is no failure, and a file the sandbox keeps from a command
//! reads as one that is not there.

use super::sandbox::Hidden;
use std::str::Chars;

/// Programs whose exit code 1, with no word on stderr, is an answer: nothing found, not
/// the same, not so.
const ANSWERING: [&str; 14] = [
    "[", "[[", "ack", "ag", "cmp", "diff", "egrep", "fgrep", "grep", "pgrep", "rg", "test",
    "which", "zgrep",
];

/// The same of git's own commands.
const GIT_ANSWERING: [&str; 5] = ["check-ignore", "diff", "grep", "merge-base", "show-ref"];

/// Programs that say on stderr why they failed, and may stand before one of those.
const SAYING_WHY: [&str; 10] = [
    ":", "cat", "cd", "echo", "export", "ls", "printf", "pwd", "set", "true",
];

/// Words that begin a construct of the shell, or go on with it, and are no command.
const RESERVED: [&str; 17] = [
    "case", "coproc", "do", "done", "elif", "else", "esac", "fi", "for", "function", "if",
    "select", "then", "until", "while", "{", "}",
];

/// Whether exit code 1 of `script`, with nothing on stderr, is an answer and no failure,
/// by the command that decides it. Only where that is plain: a script this does not
/// follow counts as failed.
pub(super) fn answers(script: &str) -> bool {
    let Some(pipelines) = pipelines(script) else {
        return false;
    };
    let last = pipelines.last().and_then(|last| last.commands.last());
    if !last.is_some_and(|words| answering(words)) {
        return false;
    }
    let fine = |words: &Vec<String>| answering(words) || SAYING_WHY.contains(&program(words).0);
    // With `set -e` or `pipefail` any of its commands may have ended it.
    let commands = || pipelines.iter().flat_map(|pipeline| &pipeline.commands);
    if commands().any(|words| program(words).0 == "set") {
        return commands().all(fine);
    }
    // Before `&&` stands another command whose exit code may be the script's.
    let from = pipelines.iter().rposition(|pipeline| !pipeline.after_and);
    pipelines[from.unwrap_or(0)..]
        .iter()
        .all(|pipeline| pipeline.commands.last().is_some_and(fine))
}

fn answering(words: &[String]) -> bool {
    let (program, args) = program(words);
    match program {
        // `command -v` looks a program up.
        "command" => true,
        "git" => {
            let mut args = args.iter().map(String::as_str);
            while let Some(arg) = args.next() {
                match arg {
                    "-C" | "-c" => {
                        args.next();
                    }
                    "config" => return args.any(|arg| arg.starts_with("--get")),
                    _ if !arg.starts_with('-') => return GIT_ANSWERING.contains(&arg),
                    _ => {}
                }
            }
            false
        }
        _ => ANSWERING.contains(&program),
    }
}

/// The program some words run, without its folder, and its arguments. What may stand
/// before a program is passed over; assignments alone do not fail, as `true` does not.
fn program(words: &[String]) -> (&str, &[String]) {
    let mut rest = words;
    while let Some((word, args)) = rest.split_first() {
        let assigns = word.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        });
        let runs = !args.first().is_some_and(|arg| arg.starts_with('-'));
        let before = matches!(word.as_str(), "!" | "time" | "env") || word == "command" && runs;
        if !assigns && !before {
            return (word.rsplit('/').next().unwrap_or(word), args);
        }
        rest = args;
    }
    ("true", rest)
}

/// Commands joined by `|`, each as its words without their quotes.
struct Pipeline {
    commands: Vec<Vec<String>>,
    /// Whether it runs only if the one before it went well.
    after_and: bool,
}

/// The pipelines of a script. None where it holds more than those: loops and other
/// constructs, subshells, here-documents, commands in the background.
fn pipelines(script: &str) -> Option<Vec<Pipeline>> {
    let begun = |after_and| Pipeline {
        commands: vec![Vec::new()],
        after_and,
    };
    let mut pipelines = vec![begun(false)];
    for token in tokens(script)? {
        let open = pipelines.last_mut()?;
        let words = open.commands.last_mut()?;
        match token {
            Token::Word(word) => words.push(word),
            // A blank line, or one that ends after what joins it to the next.
            Token::Next if words.is_empty() => {}
            Token::Pipe => open.commands.push(Vec::new()),
            Token::And => pipelines.push(begun(true)),
            Token::Next | Token::Or => pipelines.push(begun(false)),
        }
    }
    pipelines.pop_if(|last| last.commands == [Vec::<String>::new()]);
    let commands = pipelines.iter().flat_map(|pipeline| &pipeline.commands);
    commands
        .map(|words| words.first())
        .all(|word| word.is_some_and(|word| !RESERVED.contains(&word.as_str())))
        .then_some(pipelines)
}

enum Token {
    Word(String),
    Pipe,
    And,
    Or,
    /// `;` or the end of a line.
    Next,
}

fn tokens(script: &str) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = script.chars();
    while let Some(c) = chars.next() {
        let rest = chars.as_str();
        let starts = word.is_none() && !matches!(tokens.last(), Some(Token::Word(_)));
        match c {
            // What joins commands is part of the condition in `[[ … ]]`.
            '[' if starts && rest.starts_with("[ ") => {
                let (condition, rest) = rest.split_once(" ]]")?;
                let words = condition.split_whitespace();
                let words = words.map(|word| word.trim_matches(['"', '\'']).to_owned());
                tokens.push(Token::Word("[[".into()));
                tokens.extend(words.skip(1).map(Token::Word));
                chars = rest.chars();
            }
            '\'' => {
                let (text, rest) = rest.split_once('\'')?;
                word.get_or_insert_default().push_str(text);
                chars = rest.chars();
            }
            '"' => quoted(&mut chars, word.get_or_insert_default())?,
            '\\' => match chars.next()? {
                '\n' => {}
                c => word.get_or_insert_default().push(c),
            },
            '$' if rest.starts_with('(') => {
                word.get_or_insert_default();
                substitution(&mut chars)?;
            }
            '#' if word.is_none() => {
                chars = rest[rest.find('\n').unwrap_or(rest.len())..].chars();
            }
            '`' | '(' | ')' => return None,
            // `<<<` gives a word, `<<` the lines that follow.
            '<' if rest.starts_with('<') => {
                chars = rest.strip_prefix("<<")?.chars();
                word.get_or_insert_default().push_str("<<<");
            }
            '&' if rest.starts_with('>')
                || word.as_ref().is_some_and(|word| word.ends_with(['<', '>'])) =>
            {
                word.get_or_insert_default().push(c);
            }
            '\n' | ';' | '&' | '|' => {
                tokens.extend(word.take().map(Token::Word));
                let second = matches!(c, '&' | '|') && rest.starts_with(c);
                tokens.push(match c {
                    '|' if second => Token::Or,
                    '|' => Token::Pipe,
                    '&' if second => Token::And,
                    '&' => return None,
                    _ => Token::Next,
                });
                if second || c == '|' && rest.starts_with('&') {
                    chars.next();
                }
            }
            c if c.is_whitespace() => tokens.extend(word.take().map(Token::Word)),
            c => word.get_or_insert_default().push(c),
        }
    }
    tokens.extend(word.take().map(Token::Word));
    Some(tokens)
}

/// Adds what follows a `"`, up to the next one, to `word`.
fn quoted(chars: &mut Chars, word: &mut String) -> Option<()> {
    loop {
        match chars.next()? {
            '"' => return Some(()),
            '\\' => word.push(chars.next()?),
            '`' => return None,
            '$' if chars.as_str().starts_with('(') => substitution(chars)?,
            c => word.push(c),
        }
    }
}

/// Passes over the `(…)` after a `$`: how a command in it ends is not how the script does.
fn substitution(chars: &mut Chars) -> Option<()> {
    let mut depth = 0;
    loop {
        match chars.next()? {
            '(' => depth += 1,
            ')' if depth == 1 => return Some(()),
            ')' => depth -= 1,
            _ => {}
        }
    }
}

/// What else the model is told of a command that failed: of paths in what it printed, or,
/// where it printed nothing, in what it asked, that the sandbox keeps from it. `hides`
/// says how it does.
pub(super) fn hidden(
    script: &str,
    output: &[&str],
    hides: impl Fn(&str) -> Option<Hidden>,
) -> Vec<String> {
    let mut paths: Vec<String> = output.iter().flat_map(|text| missing(text)).collect();
    if output.iter().all(|text| text.trim().is_empty()) {
        paths = asked_about(script);
    }
    let mut notes = Vec::new();
    let mut told = Vec::new();
    for path in paths {
        let Some(hidden) = hides(&path).filter(|hidden| !told.contains(hidden)) else {
            continue;
        };
        let path: String = path.chars().take(200).collect();
        notes.push(match hidden {
            Hidden::Outside => format!(
                "{path} is outside what the sandbox shows commands, so it reads as missing whether or not it is there. They see the workspace, system folders and the user's tools: ask the user to put what you need into the workspace."
            ),
            Hidden::Home => format!(
                "Commands have a HOME of their own, so {path} is not in the user's: the files and settings the user keeps there cannot be read here."
            ),
            Hidden::Temporary => format!(
                "{path} is in a folder that is empty at the start of every command: keep what a later one needs in the workspace."
            ),
        });
        told.push(hidden);
    }
    notes
}

/// The paths a script asks about that ends with a test of something being there.
fn asked_about(script: &str) -> Vec<String> {
    let pipelines = pipelines(script).unwrap_or_default();
    let last = pipelines.last().and_then(|last| last.commands.last());
    match last.map(|words| program(words)) {
        Some(("test" | "[" | "[[", args)) => args
            .iter()
            .filter(|arg| arg.starts_with(['/', '~', '$']))
            .cloned()
            .collect(),
        _ => Vec::new(),
    }
}

/// The full paths `text` says are not there.
fn missing(text: &str) -> Vec<String> {
    let says_so = |line: &&str| {
        let line = line.to_ascii_lowercase();
        line.contains("no such file or directory") || line.contains("does not exist")
    };
    let mut paths = Vec::new();
    for line in text.lines().filter(says_so).take(50) {
        let mut from = 0;
        while let Some(at) = line[from..].find('/').map(|at| from + at) {
            from = at + 1;
            let before = line[..at].chars().next_back().unwrap_or(' ');
            let rest = &line[at..];
            // In quotes it may hold spaces.
            let end = match before {
                '\'' | '"' | '`' => rest.find(before),
                '‘' => rest.find('’'),
                '“' => rest.find('”'),
                _ if before.is_whitespace() || "(=:".contains(before) => {
                    rest.find(|c: char| c.is_whitespace() || "'\"`,;)".contains(c))
                }
                _ => continue,
            };
            let path = &rest[..end.unwrap_or(rest.len())];
            from = at + path.len();
            let path = path.trim_end_matches([':', '.']);
            // Not the rest of an address.
            if path.len() > 1 && !path.starts_with("//") {
                paths.push(path.to_owned());
            }
        }
    }
    paths
}

/// Told where a script is written for bash and only a plain shell is there to run it.
#[cfg(unix)]
pub(super) const PLAIN_SHELL: &str = "There is no bash here, and /bin/sh does not know its syntax: write this without [[ ]], source, arrays, <( ), {1..5} and set -o pipefail.";

/// Whether a plain shell says that it does not know a word or a sign of bash.
#[cfg(unix)]
pub(super) fn needs_bash(output: &str) -> bool {
    [
        "Syntax error: ",
        "Bad substitution",
        "[[: not found",
        "source: not found",
        "Illegal option -o pipefail",
    ]
    .iter()
    .any(|told| output.contains(told))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_code_1_of_a_search_or_a_comparison_is_an_answer() {
        for script in [
            "grep foo src/main.rs",
            "grep -rn 'a; b | c && d' . | head -5 | grep x",
            "cd app && rg --files-with-matches \"foo $(cat name.txt)\" src",
            "LC_ALL=C /usr/bin/grep -c x a.txt # none",
            "! grep -q x a.txt",
            "make 2>&1 | tee log.txt | grep -i error",
            "make; grep error log.txt",
            "make || grep error log.txt;",
            "echo '== diff ==' && diff -u a.txt b.txt > out.diff 2>&1",
            "test -f a.txt && [ -s a.txt ]",
            "[[ -f a.txt || $x == \"b c\" ]]",
            "git diff --exit-code",
            "git --no-pager -C app diff --quiet HEAD~1 -- src",
            "git grep foo",
            "git config --get user.name",
            "command -v cargo",
            "grep x <<< \"$text\"",
            "grep x a.txt \\\n  b.txt &&\n  grep y c.txt\n\n",
            "set -eu; cd app; grep x a.txt",
        ] {
            assert!(answers(script), "{script}");
        }
        for script in [
            "",
            "false",
            "make",
            "grep x a.txt; make",
            "grep x a.txt | sort | python3 count.py",
            // Tests that failed, not a search.
            "pytest && grep passed log.txt",
            "npm test && echo done && test -f a.txt",
            "set -o pipefail; pytest | grep passed",
            "set -e\npytest\ngrep passed log.txt",
            "git status",
            "git commit -m 'git diff'",
            "git config user.name x",
            "echo grep",
            // Past what is followed.
            "for f in *.rs; do grep x $f; done",
            "if grep -q x a.txt; then make; fi",
            "(cd app && make); (grep x a.txt)",
            "make & grep x a.txt",
            "grep x <<EOF\ny\nEOF",
            "`cat run.txt` grep x a.txt",
            "grep 'x a.txt",
        ] {
            assert!(!answers(script), "{script}");
        }
    }

    #[test]
    fn the_paths_a_command_says_are_missing_are_found_in_what_it_prints() {
        for (line, paths) in [
            (
                "cat: /home/ada/notes.txt: No such file or directory",
                &["/home/ada/notes.txt"][..],
            ),
            (
                "ls: cannot access '/home/ada/My Files': No such file or directory",
                &["/home/ada/My Files"],
            ),
            (
                "/bin/bash: line 1: cd: /srv/app: No such file or directory",
                &["/bin/bash", "/srv/app"],
            ),
            (
                "FileNotFoundError: [Errno 2] No such file or directory: \"/data/a.csv\"",
                &["/data/a.csv"],
            ),
            (
                "Error: ENOENT: no such file or directory, open '/data/a.json'",
                &["/data/a.json"],
            ),
            (
                "fatal: repository '/home/ada/repo' does not exist",
                &["/home/ada/repo"],
            ),
            ("open(/data/x): No such file or directory", &["/data/x"]),
            // Neither an address nor a path from here, nor a line that says no such thing.
            ("https://example.com/a does not exist", &[]),
            ("src/main.rs: No such file or directory", &[]),
            ("reading /home/ada/notes.txt", &[]),
        ] {
            assert_eq!(missing(line), paths, "{line}");
        }
    }

    #[test]
    fn a_path_the_sandbox_hides_is_told_once_for_each_reason() {
        let hides = |path: &str| match path {
            path if path.starts_with("/home/ada") => Some(Hidden::Outside),
            path if path.starts_with('~') => Some(Hidden::Home),
            path if path.starts_with("/tmp") => Some(Hidden::Temporary),
            _ => None,
        };
        let errors = "cat: /usr/a: No such file or directory\ncat: /home/ada/b: No such file or directory\ncat: /home/ada/c: No such file or directory\ncat: /tmp/d: No such file or directory\n";
        let notes = hidden("cat …", &["", errors], hides);
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(notes[0].starts_with("/home/ada/b is outside"), "{notes:?}");
        assert!(notes[1].starts_with("/tmp/d is in a folder"), "{notes:?}");
        // A test prints nothing, and what it asked about is in the script.
        for (script, count) in [
            ("test -f /home/ada/b", 1),
            ("cd app && [[ -d ~/.ssh ]]", 1),
            ("[ -e /usr/a ]", 0),
            ("grep x /home/ada/b", 0),
        ] {
            assert_eq!(hidden(script, &["", ""], hides).len(), count, "{script}");
        }
        assert!(hidden("test -f /home/ada/b", &["x", ""], hides).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_plain_shell_that_meets_bash_is_told_apart() {
        for told in [
            "/bin/sh: 1: Syntax error: \"(\" unexpected",
            "/bin/sh: 1: Bad substitution",
            "/bin/sh: 1: [[: not found",
            "/bin/sh: 0: Illegal option -o pipefail",
        ] {
            assert!(needs_bash(told), "{told}");
        }
        assert!(!needs_bash("SyntaxError: invalid syntax"));
    }
}
