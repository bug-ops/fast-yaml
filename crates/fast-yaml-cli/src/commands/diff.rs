//! Unified diff of a fixed file, built from the regions the fixes changed.

use std::io::{self, Write};
use std::ops::Range;

use fast_yaml_linter::Change;

/// Unchanged lines shown around a change.
const CONTEXT: usize = 3;

/// Whole lines that differ, as byte ranges of both texts.
struct Region {
    old: Range<usize>,
    new: Range<usize>,
}

/// Writes the unified diff from `old` to `new`, which differ where `changes` say.
pub fn write_unified(
    out: &mut impl Write,
    label: &str,
    old: &str,
    new: &str,
    changes: &[Change],
) -> io::Result<()> {
    let index = Lines::new(old);
    let regions = line_regions(old, new, &index, changes);
    if regions.is_empty() {
        return Ok(());
    }
    writeln!(out, "--- {label}\n+++ {label}")?;
    let lines: Vec<&str> = old.split_inclusive('\n').collect();
    // Regions close enough to share context are one hunk
    let numbered: Vec<(Range<usize>, &str)> = regions
        .iter()
        .map(|region| {
            let first = index.number(region.old.start);
            let count = text_of(old, &region.old).split_inclusive('\n').count();
            (first..first + count, text_of(new, &region.new))
        })
        .collect();
    let mut added_before = 0;
    let mut removed_before = 0;
    for hunk in numbered.chunk_by(|a, b| b.0.start <= a.0.end + 2 * CONTEXT) {
        let (Some(head), Some(tail)) = (hunk.first(), hunk.last()) else {
            continue;
        };
        let start = head.0.start.saturating_sub(CONTEXT);
        let end = (tail.0.end + CONTEXT).min(lines.len());
        let removed: usize = hunk.iter().map(|(old, _)| old.len()).sum();
        let added: usize = hunk
            .iter()
            .map(|(_, new)| new.split_inclusive('\n').count())
            .sum();
        let old_count = end - start;
        let new_count = old_count + added - removed;
        let new_start = start + added_before - removed_before;
        writeln!(
            out,
            "@@ -{},{old_count} +{},{new_count} @@",
            start + usize::from(old_count > 0),
            new_start + usize::from(new_count > 0),
        )?;
        let mut at = start;
        for (range, new_text) in hunk {
            write_lines(out, ' ', lines.get(at..range.start).unwrap_or_default())?;
            write_lines(out, '-', lines.get(range.clone()).unwrap_or_default())?;
            write_lines(out, '+', new_text.split_inclusive('\n'))?;
            at = range.end;
        }
        write_lines(out, ' ', lines.get(at..end).unwrap_or_default())?;
        added_before += added;
        removed_before += removed;
    }
    Ok(())
}

fn write_lines<L: AsRef<str>>(
    out: &mut impl Write,
    mark: char,
    lines: impl IntoIterator<Item = L>,
) -> io::Result<()> {
    for line in lines {
        let line = line.as_ref();
        write!(out, "{mark}{line}")?;
        if !line.ends_with('\n') {
            writeln!(out, "\n\\ No newline at end of file")?;
        }
    }
    Ok(())
}

fn text_of<'a>(text: &'a str, range: &Range<usize>) -> &'a str {
    text.get(range.clone()).unwrap_or_default()
}

/// The byte offset of every line of a text, so that no lookup scans from its start.
struct Lines {
    starts: Vec<usize>,
    len: usize,
}

impl Lines {
    fn new(text: &str) -> Self {
        let after_breaks = text.match_indices('\n').map(|(at, _)| at + 1);
        Self {
            starts: std::iter::once(0).chain(after_breaks).collect(),
            len: text.len(),
        }
    }

    /// Zero-based number of the line that holds byte `offset`.
    fn number(&self, offset: usize) -> usize {
        self.starts.partition_point(|&start| start <= offset) - 1
    }

    fn start_of(&self, offset: usize) -> usize {
        self.starts
            .get(self.number(offset))
            .copied()
            .unwrap_or_default()
    }

    /// Where the line after the one holding `offset` starts, or the end of the text.
    fn end_of(&self, offset: usize) -> usize {
        self.starts
            .get(self.number(offset) + 1)
            .copied()
            .unwrap_or(self.len)
    }
}

/// Widens every change to whole lines and joins the ones that then touch.
fn line_regions(old: &str, new: &str, lines: &Lines, changes: &[Change]) -> Vec<Region> {
    let at_line_start =
        |text: &str, at: usize| at == 0 || text.as_bytes().get(at - 1) == Some(&b'\n');
    let mut regions: Vec<Region> = Vec::new();
    for change in changes {
        let start = lines.start_of(change.old.start);
        let new_start = change.new.start - (change.old.start - start).min(change.new.start);
        let rest = if at_line_start(old, change.old.end) && at_line_start(new, change.new.end) {
            0
        } else {
            lines.end_of(change.old.end) - change.old.end
        };
        let end = change.old.end + rest;
        let new_end = change.new.end + rest;
        match regions.last_mut() {
            Some(last) if start <= last.old.end => {
                last.old.end = end;
                last.new.end = new_end;
            }
            _ => regions.push(Region {
                old: start..end,
                new: new_start..new_end,
            }),
        }
    }
    regions
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diff(old: &str, new: &str, changes: &[(Range<usize>, Range<usize>)]) -> String {
        let changes: Vec<Change> = changes
            .iter()
            .map(|(old, new)| Change {
                old: old.clone(),
                new: new.clone(),
            })
            .collect();
        let mut out = Vec::new();
        write_unified(&mut out, "f", old, new, &changes).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn a_change_within_a_line_shows_the_whole_line() {
        assert_eq!(
            diff("---\na: 1  \n...\n", "---\na: 1\n...\n", &[(8..10, 8..8)]),
            "--- f\n+++ f\n@@ -1,3 +1,3 @@\n ---\n-a: 1  \n+a: 1\n ...\n"
        );
    }

    #[test]
    fn an_inserted_line_and_a_missing_final_newline() {
        assert_eq!(
            diff("a: 1", "---\na: 1\n", &[(0..0, 0..4), (4..4, 8..9)]),
            "--- f\n+++ f\n@@ -1,1 +1,2 @@\n-a: 1\n\\ No newline at end of file\n+---\n+a: 1\n"
        );
    }

    #[test]
    fn distant_changes_are_separate_hunks_with_shifted_numbers() {
        let old = "x \n1\n2\n3\n4\n5\n6\n7\ny \n";
        let new = "x\n1\n2\n3\n4\n5\n6\n7\ny\n";
        let found = diff(old, new, &[(1..2, 1..1), (18..19, 17..17)]);
        assert!(found.contains("@@ -1,4 +1,4 @@\n-x \n+x\n 1\n"), "{found}");
        assert!(
            found.contains("@@ -6,4 +6,4 @@\n 5\n 6\n 7\n-y \n+y\n"),
            "{found}"
        );
    }
    #[test]
    fn many_changes_of_a_large_text_do_not_rescan_it() {
        let old = format!("{}{}\n", "a \n".repeat(200_000), "x".repeat(4 << 20));
        let lines = Lines::new(&old);
        let changes: Vec<Change> = (0..200_000)
            .map(|i| Change {
                old: 600_000 + i..600_000 + i,
                new: 600_000 + i..600_000 + i,
            })
            .collect();
        assert_eq!(line_regions(&old, &old, &lines, &changes).len(), 1);
        assert_eq!(lines.number(599_999), 199_999);
        assert_eq!(lines.number(600_000), 200_000);
    }
}
