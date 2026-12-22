//! Where the hunks of a patch belong in a file. Their context and the lines they take
//! out are looked for as written, then with what models get wrong left aside; the context
//! that stays is always the file's own. A hunk that fits several places, with nothing to
//! tell which is meant, is turned away rather than made in one of them.

use super::{
    super::{
        edit::{Edited, Places, line_spans, listed, missing, plain, replaced, with_mark},
        files::uses_crlf,
    },
    text::{Hunk, Line, Side},
};
use std::{borrow::Cow, ops::Range};

/// `before` with `hunks` made in it one after another, each in what the ones before it
/// left. Where their text stands goes to `places`.
pub(super) fn applied(before: &str, hunks: &[Hunk], places: &mut Places) -> Result<String, String> {
    let mut text = before.to_owned();
    let mut done = Done::default();
    for (index, hunk) in hunks.iter().enumerate() {
        let name = tf!("第 {} 段", "hunk {}", index + 1);
        let edited = with_mark(&text, |text| File::of(text).changed(hunk, &name, &mut done))?;
        places.add(&edited);
        text = edited.text;
    }
    Ok(text)
}

/// What the hunks made so far say of where the next one goes.
#[derive(Default)]
struct Done {
    /// The line after the last of them.
    next: usize,
    /// How many lines they added, less those they took out: the numbers of a unified
    /// diff count the lines as they were.
    moved: isize,
}

struct File<'a> {
    text: &'a str,
    /// Where each line starts, where its text ends, and where the next one starts.
    lines: Vec<(usize, usize, usize)>,
}

/// Whether a line of the file reads as one of a patch.
type Same = fn(&str, &str) -> bool;

/// In this order: as written, with the spaces at its end left out, and with characters
/// that only look alike taken for each other.
const READINGS: [Same; 3] = [
    |line, wanted| line == wanted,
    |line, wanted| line.trim_end() == wanted.trim_end(),
    |line, wanted| plain(line.trim_end()) == plain(wanted.trim_end()),
];

impl<'a> File<'a> {
    fn of(text: &'a str) -> Self {
        Self {
            text,
            lines: line_spans(text),
        }
    }

    fn line(&self, at: usize) -> &'a str {
        &self.text[self.lines[at].0..self.lines[at].1]
    }

    /// The text with one hunk made in it.
    fn changed(&self, hunk: &Hunk, name: &str, done: &mut Done) -> Result<Edited, String> {
        let (start, lines, indent) = self.place(hunk, name, done)?;
        let mut parts = Vec::new();
        let mut at = start;
        let mut rest = lines.iter().peekable();
        while rest.peek().is_some() {
            if rest.next_if(|line| line.side == Side::Both).is_some() {
                at += 1;
                continue;
            }
            let first = at;
            let mut added = Vec::new();
            while let Some(line) = rest.next_if(|line| line.side != Side::Both) {
                match line.side {
                    Side::Old => at += 1,
                    _ => added.push(line),
                }
            }
            parts.push(self.part(first..at, &added, indent));
        }
        let count = |side| lines.iter().filter(|line| line.on(side)).count();
        let (old, new) = (count(Side::Old), count(Side::New));
        done.next = start + new;
        done.moved += new as isize - old as isize;
        replaced(self.text, parts)
    }

    /// The bytes the lines `old` take up, and the text of `added` to stand there: each in
    /// the line ending of the line it replaces, or as those around it end.
    fn part(
        &self,
        old: Range<usize>,
        added: &[&Line],
        indent: &str,
    ) -> (Range<usize>, Cow<'static, str>) {
        let ending = |at: usize| {
            let line = self.lines.get(at)?;
            Some(&self.text[line.1..line.2]).filter(|ending| !ending.is_empty())
        };
        let before = old.start.checked_sub(1);
        let usual = old
            .clone()
            .rev()
            .find_map(ending)
            .or_else(|| before.and_then(ending))
            .or_else(|| ending(old.end))
            .unwrap_or(match uses_crlf(self.text) {
                true => "\r\n",
                false => "\n",
            });
        let start = self
            .lines
            .get(old.start)
            .map_or(self.text.len(), |line| line.0);
        let end = match old.is_empty() {
            true => start,
            false => self.lines[old.end - 1].2,
        };
        let last = old.end == self.lines.len();
        let mut new = String::new();
        // After a last line without a line break of its own.
        if !added.is_empty() && start > 0 && !self.text[..start].ends_with('\n') {
            new.push_str(usual);
        }
        for (index, line) in added.iter().enumerate() {
            if !line.text.trim().is_empty() {
                new.push_str(indent);
            }
            new.push_str(line.text);
            // A patch says so where the last line is to have no line break.
            if !(line.unterminated && last && index + 1 == added.len()) {
                new.push_str(old.clone().nth(index).and_then(ending).unwrap_or(usual));
            }
        }
        (start..end, new.into())
    }

    /// The line a hunk starts at, with those of its lines that count and the indentation
    /// they left out.
    fn place<'h, 'p>(
        &self,
        hunk: &'h Hunk<'p>,
        name: &str,
        done: &Done,
    ) -> Result<(usize, &'h [Line<'p>], &'a str), String> {
        let mut lines = &hunk.lines[..];
        if !lines.iter().any(|line| line.on(Side::Old)) {
            return Ok((self.insertion(hunk, name, done)?, lines, ""));
        }
        loop {
            let old: Vec<&Line> = lines.iter().filter(|line| line.on(Side::Old)).collect();
            // A line of context may have lost the space that marks it, which leaves the
            // line itself without its first one.
            for unmarked in [false, true] {
                for same in READINGS {
                    let starts = self.starts(&old, |at, line| {
                        let read = self.line(at);
                        same(read, line.text)
                            || unmarked
                                && line.side == Side::Both
                                && read
                                    .strip_prefix(' ')
                                    .is_some_and(|read| same(read, line.text))
                    });
                    if !starts.is_empty() {
                        let start = self.chosen(&starts, old.len(), hunk, name, done)?;
                        return Ok((start, lines, ""));
                    }
                }
            }
            let starts = self.starts(&old, |_, _| true);
            let starts: Vec<usize> = starts
                .into_iter()
                .filter(|start| self.indent(*start, &old).is_some())
                .collect();
            if !starts.is_empty() {
                let start = self.chosen(&starts, old.len(), hunk, name, done)?;
                return Ok((start, lines, self.indent(start, &old).unwrap_or_default()));
            }
            // Blank lines at its ends may be the patch's own.
            let blank = |line: &Line| line.side == Side::Both && line.text.trim().is_empty();
            let mut inner = lines;
            while let Some((first, rest)) = inner.split_first()
                && blank(first)
            {
                inner = rest;
            }
            while let Some((last, rest)) = inner.split_last()
                && blank(last)
            {
                inner = rest;
            }
            if inner.len() == lines.len() || !inner.iter().any(|line| line.on(Side::Old)) {
                let mut text = String::new();
                for line in old {
                    text.push_str(line.text);
                    text.push('\n');
                }
                return Err(missing(self.text, &text, name));
            }
            lines = inner;
        }
    }

    /// The lines from which the file reads as `old`.
    fn starts(&self, old: &[&Line], same: impl Fn(usize, &Line) -> bool) -> Vec<usize> {
        let end = (self.lines.len() + 1).saturating_sub(old.len());
        (0..end)
            .filter(|start| {
                let mut lines = old.iter().enumerate();
                lines.all(|(offset, line)| same(start + offset, line))
            })
            .collect()
    }

    /// The spaces every line of `old` is short of at its start, where that is all that
    /// tells it from the lines from `start` on.
    fn indent(&self, start: usize, old: &[&Line]) -> Option<&'a str> {
        let (offset, first) = old
            .iter()
            .enumerate()
            .find(|(_, line)| !line.text.trim().is_empty())?;
        let read = self.line(start + offset);
        let indent = read.trim_end().strip_suffix(first.text.trim_end())?;
        let same = |(offset, line): (usize, &&Line)| {
            let read = self.line(start + offset).trim_end();
            match line.text.trim().is_empty() {
                true => read.is_empty(),
                false => read.strip_prefix(indent) == Some(line.text.trim_end()),
            }
        };
        (indent.trim().is_empty() && old.iter().enumerate().all(same)).then_some(indent)
    }

    /// Which of the places a hunk of `count` lines fits is the one meant.
    fn chosen(
        &self,
        starts: &[usize],
        count: usize,
        hunk: &Hunk,
        name: &str,
        done: &Done,
    ) -> Result<usize, String> {
        let end = self.lines.len();
        if hunk.at_end && starts.contains(&end.saturating_sub(count)) {
            return Ok(end - count);
        }
        let counted = hunk.counted.map(|(line, _)| {
            let line = line.saturating_sub(1);
            line.saturating_add_signed(done.moved)
        });
        if let Some(line) = counted.filter(|line| starts.contains(line)) {
            return Ok(line);
        }
        let one = |starts: &[usize]| match starts {
            [start] => Some(*start),
            _ => None,
        };
        let after = |starts: &[usize]| -> Vec<usize> {
            let later = starts.iter().copied();
            later.filter(|start| *start >= done.next).collect()
        };
        // The first place after the line an `@@` names, before that line comes again.
        let anchors = self.anchored(&hunk.anchors);
        let led: Vec<usize> = anchors
            .iter()
            .enumerate()
            .filter_map(|(index, from)| {
                let to = anchors.get(index + 1).unwrap_or(&end);
                starts
                    .iter()
                    .copied()
                    .find(|start| (from..to).contains(&start))
            })
            .collect();
        if let Some(start) = one(&led).or_else(|| one(&after(&led))) {
            return Ok(start);
        }
        // Where a unified diff names a line, it only says what git found above the hunk.
        if led.is_empty()
            && counted.is_none()
            && let Some(anchor) = anchors.first()
        {
            return Err(tf!(
                "{name}只符合第 {} 行，却在 @@ 所写的“{}”（第 {} 行）之前；文件可能已变化，请重新读取",
                "{name} fits only at line {}, before the line its @@ names, \"{}\" at line {}; the file may have changed, read it again",
                listed(starts.iter().map(|start| start + 1)),
                self.line(*anchor).trim(),
                anchor + 1
            ));
        }
        if let Some(start) = one(starts).or_else(|| one(&after(starts))) {
            return Ok(start);
        }
        // Models often count wrong: a number decides only where one place is much nearer
        // to it than any other.
        if let Some(line) = counted {
            let mut near: Vec<(usize, usize)> = starts
                .iter()
                .map(|start| (start.abs_diff(line), *start))
                .collect();
            near.sort_unstable();
            if near[0].0 * 4 < near[1].0 {
                return Ok(near[0].1);
            }
        }
        Err(tf!(
            "{name}符合 {} 处（第 {} 行）；请多写几行上下文，或用 @@ 行写出它所在的函数或类",
            "{name} fits {} places, at lines {}; give more lines of context, or name the function or class it is in on an @@ line",
            starts.len(),
            listed(starts.iter().map(|start| start + 1))
        ))
    }

    /// The lines the text after the `@@`s of a hunk leads to: those that read as the last
    /// of them, each the first after a line that reads as the one before it.
    fn anchored(&self, anchors: &[&str]) -> Vec<usize> {
        let mut found = Vec::new();
        for (index, anchor) in anchors.iter().enumerate() {
            let lines = self.reading(anchor);
            found = match index {
                0 => lines,
                _ => found
                    .iter()
                    .enumerate()
                    .filter_map(|(index, from)| {
                        let to = found.get(index + 1).copied().unwrap_or(usize::MAX);
                        let mut lines = lines.iter().copied();
                        lines.find(|line| (from + 1..to).contains(line))
                    })
                    .collect(),
            };
        }
        found
    }

    /// The lines that read as the text after an `@@`; where none does, those that start
    /// with it.
    fn reading(&self, anchor: &str) -> Vec<usize> {
        let wanted = plain(anchor.trim());
        let lines = |same: Same| -> Vec<usize> {
            (0..self.lines.len())
                .filter(|at| same(&plain(self.line(*at).trim()), &wanted))
                .collect()
        };
        let whole = lines(|line, wanted| line == wanted);
        match whole.is_empty() {
            true => lines(|line, wanted| line.starts_with(wanted)),
            false => whole,
        }
    }

    /// The line before which a hunk that only adds lines puts them: after the line its
    /// `@@` names or counts, else at the end of the file.
    fn insertion(&self, hunk: &Hunk, name: &str, done: &Done) -> Result<usize, String> {
        let end = self.lines.len();
        if hunk.at_end {
            return Ok(end);
        }
        if let Some((line, count)) = hunk.counted {
            let line = line.saturating_add_signed(done.moved);
            if count == 0 && line <= end {
                return Ok(line);
            }
            return Err(tf!(
                "{name}只有新增的行，没有上下文，无法确定位置；请带上它前后的几行",
                "{name} only adds lines and has no context to place them by; include a few lines around it"
            ));
        }
        let Some(anchor) = hunk.anchors.last() else {
            return Ok(end);
        };
        let found = self.anchored(&hunk.anchors);
        let later: Vec<usize> = found
            .iter()
            .copied()
            .filter(|line| *line >= done.next)
            .collect();
        match (&found[..], &later[..]) {
            ([line], _) | (_, [line]) => Ok(line + 1),
            ([], _) => {
                let anchor = anchor.trim();
                let what = tf!(
                    "{name}的 @@ 行“{anchor}”",
                    "the @@ line \"{anchor}\" of {name}"
                );
                Err(missing(self.text, anchor, &what))
            }
            _ => Err(tf!(
                "{name}的 @@ 行“{}”有 {} 处（第 {} 行）；请带上新增内容前后的几行",
                "the @@ line \"{}\" of {name} is there {} times, at lines {}; include a few lines around those it adds",
                anchor.trim(),
                found.len(),
                listed(found.iter().map(|line| line + 1))
            )),
        }
    }
}
