//! Provides line coverage read from the report of a coverage tool — LCOV, or a Go cover
//! profile — and carried across a change by its diff, to support a tests lens that may
//! remove tests only while every line they ran is still run so that a program, not the
//! lens, says whether coverage held.

use std::collections::{BTreeMap, BTreeSet};

use super::flags::{FileDiff, parse_diff};

/// The lines of each file, by its path from the repository's top, that the
/// tool measured and that a test ran.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Coverage {
    pub measured: BTreeMap<String, BTreeSet<usize>>,
    pub covered: BTreeMap<String, BTreeSet<usize>>,
}

/// Where the tool's paths start, to give each file its path from the top.
pub struct Paths<'a> {
    /// The repository's top as the tool may print it, each spelling of it.
    pub tops: &'a [String],
    /// The folder the tool ran in, from the top: `` or `app/`.
    pub project: &'a str,
    /// The Go module path, when the project is one.
    pub module: Option<&'a str>,
}

impl Paths<'_> {
    fn of(&self, raw: &str) -> String {
        if let Some(rest) = self
            .tops
            .iter()
            .find_map(|top| raw.strip_prefix(top.as_str()))
        {
            return rest.trim_start_matches('/').to_owned();
        }
        let raw = self
            .module
            .and_then(|module| raw.strip_prefix(module))
            .map_or(raw, |rest| rest.trim_start_matches('/'));
        format!("{}{raw}", self.project)
    }
}

impl Coverage {
    fn mark(&mut self, file: &str, line: usize, ran: bool) {
        self.measured
            .entry(file.to_owned())
            .or_default()
            .insert(line);
        if ran {
            self.covered
                .entry(file.to_owned())
                .or_default()
                .insert(line);
        }
    }

    /// Reads an LCOV report, or a Go cover profile, which starts `mode:`.
    #[must_use]
    pub fn parse(text: &str, paths: &Paths<'_>) -> Coverage {
        let mut coverage = Coverage::default();
        if text.starts_with("mode:") {
            // `path:12.5,14.2 3 1`: lines 12 to 14, ran once.
            for line in text.lines().skip(1) {
                let Some((place, counts)) = line.rsplit_once(':').and_then(|(file, rest)| {
                    let (span, counts) = rest.split_once(' ')?;
                    Some(((file, span), counts))
                }) else {
                    continue;
                };
                let (file, span) = place;
                let line_of = |part: &str| part.split('.').next()?.parse::<usize>().ok();
                let (Some(first), Some(last)) = span
                    .split_once(',')
                    .map_or((None, None), |(a, b)| (line_of(a), line_of(b)))
                else {
                    continue;
                };
                let ran = counts.rsplit(' ').next().is_some_and(|count| count != "0");
                let file = paths.of(file);
                for number in first..=last {
                    coverage.mark(&file, number, ran);
                }
            }
            return coverage;
        }
        let mut file = String::new();
        for line in text.lines() {
            if let Some(path) = line.strip_prefix("SF:") {
                file = paths.of(path.trim());
            } else if let Some(data) = line.strip_prefix("DA:") {
                let mut parts = data.split(',');
                let number = parts.next().and_then(|part| part.parse::<usize>().ok());
                let hits = parts
                    .next()
                    .and_then(|part| part.trim().parse::<f64>().ok());
                if let (Some(number), Some(hits)) = (number, hits) {
                    coverage.mark(&file, number, hits > 0.0);
                }
            }
        }
        coverage
    }

    /// Covered and measured lines over the files `keep` accepts.
    #[must_use]
    pub fn totals(&self, keep: &dyn Fn(&str) -> bool) -> (usize, usize) {
        let count = |map: &BTreeMap<String, BTreeSet<usize>>| {
            map.iter()
                .filter(|(file, _)| keep(file))
                .map(|(_, lines)| lines.len())
                .sum()
        };
        (count(&self.covered), count(&self.measured))
    }
}

/// Where old line `old` of a file is after `diff`: none when the diff removed
/// it. The k-th line the diff keeps of the old file is the k-th line it did
/// not add to the new one.
fn carried(diff: Option<&FileDiff>, old: usize) -> Option<usize> {
    let Some(diff) = diff else {
        return Some(old);
    };
    if diff.removed.iter().any(|(number, _)| *number == old) {
        return None;
    }
    let kept_before = old - diff.removed.iter().filter(|(n, _)| *n < old).count();
    let added: BTreeSet<usize> = diff.added.iter().map(|(number, _)| *number).collect();
    (1..)
        .filter(|new| !added.contains(new))
        .nth(kept_before - 1)
}

/// The lines a test ran `before` that it no longer runs `after` the change
/// `diff` (a `-U0` diff from before to after), as `path:line` after it. A
/// line the change removed or rewrote is not compared: it is not the same line.
#[must_use]
pub fn lost(before: &Coverage, after: &Coverage, diff: &str) -> Vec<String> {
    let diffs = parse_diff(diff);
    let empty = BTreeSet::new();
    let mut lost = Vec::new();
    for (file, lines) in &before.covered {
        let changed = diffs.iter().find(|diff| &diff.path == file);
        let now = after.covered.get(file).unwrap_or(&empty);
        for line in lines {
            if let Some(new) = carried(changed, *line)
                && !now.contains(&new)
            {
                lost.push(format!("{file}:{new}"));
            }
        }
    }
    lost
}

/// The lines of `diff` that the change wrote, by file and new line number.
#[must_use]
pub fn written(diff: &str) -> BTreeMap<String, BTreeSet<usize>> {
    parse_diff(diff)
        .into_iter()
        .map(|file| {
            let lines = file.added.iter().map(|(number, _)| *number).collect();
            (file.path, lines)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Kept as a unit test: the carry of lines across a diff decides whether a
    /// lens is discarded, and no outer test can reach its offsets cheaply: insertions, removals
    /// and a rewrite in one file, and a file the change deleted.
    #[test]
    fn covered_lines_are_carried_across_a_diff_and_only_a_line_still_there_is_lost() {
        let paths = Paths {
            tops: &["/work/repo".to_owned()],
            project: "",
            module: None,
        };
        let before = Coverage::parse(
            "SF:/work/repo/src/a.js\nDA:1,1\nDA:2,3\nDA:5,1\nDA:9,2\nDA:10,0\nend_of_record\nSF:test/a.test.js\nDA:1,1\nend_of_record\n",
            &paths,
        );
        assert_eq!(before.totals(&|_| true), (5, 6));
        // Line 2 is rewritten, two lines go in after 3, line 5 goes, so old 9 is new 10.
        let diff = "--- a/src/a.js\n+++ b/src/a.js\n@@ -2 +2 @@\n-old\n+new\n@@ -3,0 +4,2 @@\n+x\n+y\n@@ -5 +6,0 @@\n-gone\n--- a/test/a.test.js\n+++ /dev/null\n@@ -1 +0,0 @@\n-test\n";
        let after = Coverage::parse(
            "SF:src/a.js\nDA:1,1\nDA:2,0\nDA:10,0\nDA:11,1\nend_of_record\n",
            &paths,
        );
        assert_eq!(lost(&before, &after, diff), vec!["src/a.js:10"]);
        assert_eq!(written(diff)["src/a.js"], BTreeSet::from([2, 4, 5]));
        let go = Coverage::parse(
            "mode: set\nexample.com/m/sum/sum.go:3.20,5.2 2 1\nexample.com/m/sum/sum.go:7.1,7.9 1 0\n",
            &Paths {
                tops: &[],
                project: "app/",
                module: Some("example.com/m"),
            },
        );
        assert_eq!(go.totals(&|_| true), (3, 4));
        assert!(go.covered["app/sum/sum.go"].contains(&4));
    }
}
