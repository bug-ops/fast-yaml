//! Applying the safe suggestions of diagnostics to the source, and proving that doing so kept
//! the data and did not trade one problem for another.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use fast_yaml_core::limits::StreamBudget;
use fast_yaml_core::{NormalizedInput, Parser, Value};

use crate::config::{CanonicalPath, RuleName};
use crate::scan::lint_load_options;
use crate::sink::{Retention, Totals};
use crate::{
    Applicability, Diagnostic, DiagnosticCode, DiagnosticSink, LintError, LintSource, Linter,
    Severity, Suggestion,
};

/// Combined passes after which fixing stops, whatever is left.
const MAX_PASSES: usize = 10;

/// A region of the original text and what replaces it, as byte ranges of both texts.
///
/// Changes are sorted and disjoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// The replaced bytes of the original.
    pub old: Range<usize>,
    /// The bytes that replace them in the new text.
    pub new: Range<usize>,
}

/// The result of one pass of [`apply_fixes`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edited {
    /// The edited text.
    pub text: String,
    /// How many diagnostics of each code and severity were fixed.
    pub applied: BTreeMap<(DiagnosticCode, Severity), usize>,
    /// Fixes left out because they overlap an earlier one.
    pub skipped: usize,
    /// What changed, against the text given.
    pub changes: Vec<Change>,
}

/// One replacement in the text given to [`apply_fixes`].
struct Edit<'d> {
    range: Range<usize>,
    replacement: &'d str,
    key: (DiagnosticCode, Severity),
}

/// Applies the first [`Applicability::Safe`] suggestion of every diagnostic to `source`, the
/// text the diagnostics were reported for.
///
/// Of two overlapping edits, the one that starts first is applied. This changes text only; it
/// does not check the result, which [`fix_source`] does.
///
/// # Errors
///
/// Returns [`LintError`] when `source` is not valid input.
///
/// # Examples
///
/// ```
/// use fast_yaml_linter::{Linter, apply_fixes};
///
/// let source = "a: 1   \n";
/// let diagnostics = Linter::default().lint(source)?;
/// assert_eq!(apply_fixes(source, &diagnostics)?.text, "a: 1\n");
/// # Ok::<(), fast_yaml_linter::LintError>(())
/// ```
pub fn apply_fixes(source: &str, diagnostics: &[Diagnostic]) -> Result<Edited, LintError> {
    edit(source, diagnostics)
}

/// [`apply_fixes`] over any selection of diagnostics, so a caller need not clone the chosen ones.
fn edit<'d>(
    source: &str,
    diagnostics: impl IntoIterator<Item = &'d Diagnostic>,
) -> Result<Edited, LintError> {
    let input = NormalizedInput::new(source)?;
    let mut edits: Vec<Edit<'d>> = diagnostics
        .into_iter()
        .filter_map(|diagnostic| {
            let Suggestion {
                span, replacement, ..
            } = diagnostic
                .suggestions
                .iter()
                .find(|s| s.applicability == Applicability::Safe)?;
            Some(Edit {
                range: input.original_offset(span.start.offset())
                    ..input.original_offset(span.end.offset()),
                replacement: replacement.as_deref().unwrap_or_default(),
                key: (diagnostic.code.clone(), diagnostic.severity),
            })
        })
        .collect();
    edits.sort_by_key(|edit| (edit.range.start, edit.range.end));
    Ok(splice(source, edits))
}

fn splice(source: &str, edits: Vec<Edit<'_>>) -> Edited {
    // Inserted line breaks follow the file, unless the pass is converting them
    let crlf = source.contains("\r\n")
        && !edits
            .iter()
            .any(|edit| edit.key.0.as_str() == RuleName::NewLines.as_str());
    let mut text = String::with_capacity(source.len());
    let mut applied = BTreeMap::new();
    let mut changes: Vec<Change> = Vec::new();
    let mut skipped = 0;
    let mut copied = 0;
    // Where the last edit started: two insertions at one place overlap too
    let mut last_start = None;
    for edit in edits {
        let Range { start, end } = edit.range;
        let Some(unchanged) = source.get(copied..start) else {
            skipped += 1;
            continue;
        };
        if last_start == Some(start) || source.get(start..end).is_none() {
            skipped += 1;
            continue;
        }
        text.push_str(unchanged);
        let from = text.len();
        text.push_str(edit.replacement);
        // A line appended to a file that ends with a line break ends with one too
        if start == source.len() && source.ends_with('\n') && !edit.replacement.ends_with('\n') {
            text.push('\n');
        }
        if crlf {
            let inserted = text.split_off(from).replace('\n', "\r\n");
            text.push_str(&inserted);
        }
        changes.push(Change {
            old: start..end,
            new: from..text.len(),
        });
        copied = end;
        last_start = Some(start);
        *applied.entry(edit.key).or_insert(0) += 1;
    }
    text.push_str(source.get(copied..).unwrap_or_default());
    Edited {
        text,
        applied,
        skipped,
        changes,
    }
}

/// Composes `changes` (original to current) with `next` (current to newer) into original to newer.
///
/// Both are sweeps over the current text, where changes that touch become one.
fn compose(changes: &[Change], next: &[Change]) -> Vec<Change> {
    let mut composed = Vec::with_capacity(changes.len() + next.len());
    let mut earlier = changes.iter().peekable();
    let mut later = next.iter().peekable();
    // Where the last consumed change of each list ends, on both of its sides. Outside the
    // changes the two texts of a list differ only by this shift
    let (mut original_end, mut current_end) = (0, 0);
    let (mut base_end, mut newer_end) = (0, 0);
    loop {
        let start = match (earlier.peek(), later.peek()) {
            (Some(a), Some(b)) => a.new.start.min(b.old.start),
            (Some(a), None) => a.new.start,
            (None, Some(b)) => b.old.start,
            (None, None) => break,
        };
        let old_start = original_end + (start - current_end);
        let new_start = newer_end + (start - base_end);
        let mut end = start;
        loop {
            if let Some(a) = earlier.next_if(|a| a.new.start <= end) {
                end = end.max(a.new.end);
                (original_end, current_end) = (a.old.end, a.new.end);
            } else if let Some(b) = later.next_if(|b| b.old.start <= end) {
                end = end.max(b.old.end);
                (base_end, newer_end) = (b.old.end, b.new.end);
            } else {
                break;
            }
        }
        composed.push(Change {
            old: old_start..original_end + (end - current_end),
            new: new_start..newer_end + (end - base_end),
        });
    }
    composed
}

/// What fixing a source did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FixOutcome {
    /// No diagnostic has a safe fix.
    Unchanged,
    /// The source was fixed.
    Fixed(Fixed),
    /// Every fix was refused by the check, so nothing changes.
    Rejected {
        /// The rules whose fixes were refused.
        rejected_rules: Vec<DiagnosticCode>,
    },
}

/// A fixed source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fixed {
    /// The new text.
    pub text: String,
    /// Diagnostics fixed.
    pub applied: usize,
    /// What changed, against the source given.
    pub changes: Vec<Change>,
    /// Rules whose fixes were refused because they changed the data or added problems.
    pub rejected_rules: Vec<DiagnosticCode>,
    /// Whether fixing stopped at its pass limit with safe fixes left.
    pub incomplete: bool,
}

/// One accepted state of the source.
struct State {
    text: String,
    diagnostics: Vec<Diagnostic>,
    totals: Totals,
}

struct Fixer<'l> {
    linter: &'l Linter,
    path: Option<&'l CanonicalPath>,
    documents: Vec<Value>,
    changes: Vec<Change>,
    applied: usize,
    rejected: BTreeSet<DiagnosticCode>,
}

impl Fixer<'_> {
    fn lint(&self, text: String) -> Result<State, LintError> {
        let source = LintSource::new(&text)?;
        // Every severity is fixable, and unfixable findings need not be kept
        let sink =
            DiagnosticSink::unbounded().retaining(Retention::SafeFixes(self.rejected.clone()));
        let (diagnostics, totals) = self.linter.run_into(&source, self.path, sink)?;
        Ok(State {
            text,
            diagnostics,
            totals,
        })
    }

    /// The documents a fix must keep. A text that holds bytes but no document counts as one
    /// null, so that no fix empties a file of blank lines.
    fn documents(&self, text: &str) -> Result<Vec<Value>, LintError> {
        let mut documents = Parser::parse_normalized(
            &NormalizedInput::new(text)?,
            &StreamBudget::new(self.linter.config().parse_limits),
            lint_load_options(),
        )?;
        if documents.is_empty() && !text.is_empty() {
            documents.push(Value::Null);
        }
        Ok(documents)
    }

    /// Applies the fixes of the diagnostics `wanted` and returns the new state if it passes:
    /// the same documents, and of no kind more diagnostics than before less the fixed ones.
    fn attempt(
        &mut self,
        state: &State,
        wanted: impl Fn(&DiagnosticCode) -> bool,
    ) -> Result<Attempt, LintError> {
        let chosen = state
            .diagnostics
            .iter()
            .filter(|d| wanted(&d.code) && !self.rejected.contains(&d.code));
        let edited = edit(&state.text, chosen)?;
        if edited.text == state.text {
            return Ok(Attempt::Nothing);
        }
        // A candidate that does not parse or lint is refused like any other
        if self.documents(&edited.text).ok().as_ref() != Some(&self.documents) {
            return Ok(Attempt::Refused);
        }
        let Ok(candidate) = self.lint(edited.text) else {
            return Ok(Attempt::Refused);
        };
        let clean = candidate.totals.iter().all(|(key, &count)| {
            let before = state.totals.get(key).copied().unwrap_or_default();
            let fixed = edited.applied.get(key).copied().unwrap_or_default();
            count <= before.saturating_sub(fixed)
        });
        if !clean {
            return Ok(Attempt::Refused);
        }
        self.changes = compose(&self.changes, &edited.changes);
        self.applied += edited.applied.values().sum::<usize>();
        Ok(Attempt::Accepted(candidate))
    }

    /// Tries the rules one by one, in registry order, dropping the ones that are refused.
    fn attempt_by_rule(&mut self, mut state: State) -> Result<(State, bool), LintError> {
        let linter = self.linter;
        let mut progressed = false;
        for rule in linter.registry().rules() {
            let code = DiagnosticCode::from(rule.info().id());
            match self.attempt(&state, |found| *found == code)? {
                Attempt::Accepted(next) => {
                    state = next;
                    progressed = true;
                }
                Attempt::Refused => {
                    self.rejected.insert(code);
                }
                Attempt::Nothing => {}
            }
        }
        Ok((state, progressed))
    }
}

enum Attempt {
    Nothing,
    Refused,
    Accepted(State),
}

/// Fixes `source`, the text of the file at `path`, with the safe suggestions of `linter`.
///
/// Fixes are applied in passes until none is left or ten passes have run. A pass is kept only
/// when every document has the same value as before and no code and severity has more
/// diagnostics than before less the ones fixed; otherwise its rules are tried one at a time and
/// the offending ones are reported in the outcome.
///
/// [`LintConfig::max_diagnostics`](crate::LintConfig::max_diagnostics) does not limit what is
/// fixed; every safe fix of a pass is applied, and [`Fixed::incomplete`] says when fixes are
/// left after the last pass.
///
/// # Errors
///
/// Returns [`LintError`] when `source` cannot be linted.
///
/// # Examples
///
/// ```
/// use fast_yaml_linter::{FixOutcome, Linter, fix_source};
///
/// let outcome = fix_source(&Linter::default(), "a: 1   \n", None)?;
/// let FixOutcome::Fixed(fixed) = outcome else { panic!("{outcome:?}") };
/// assert_eq!(fixed.text, "a: 1\n");
/// # Ok::<(), fast_yaml_linter::LintError>(())
/// ```
pub fn fix_source(
    linter: &Linter,
    source: &str,
    path: Option<&CanonicalPath>,
) -> Result<FixOutcome, LintError> {
    linter.config().max_input_bytes.check(source.len())?;
    let mut fixer = Fixer {
        linter,
        path,
        documents: Vec::new(),
        changes: Vec::new(),
        applied: 0,
        rejected: BTreeSet::new(),
    };
    let mut state = fixer.lint(source.to_owned())?;
    fixer.documents = fixer.documents(source)?;
    let mut incomplete = false;
    let mut passes = 0;
    // Fixes applied when the refused rules were last given another chance
    let mut retried_at = 0;
    loop {
        if passes == MAX_PASSES {
            incomplete = !apply_fixes(&state.text, &state.diagnostics)?
                .applied
                .is_empty();
            break;
        }
        passes += 1;
        match fixer.attempt(&state, |_| true)? {
            Attempt::Accepted(next) => state = next,
            // What was refused may pass once other fixes are in, so it is tried again for as
            // long as that changes something
            Attempt::Nothing if !fixer.rejected.is_empty() && fixer.applied > retried_at => {
                retried_at = fixer.applied;
                fixer.rejected.clear();
                state = fixer.lint(state.text)?;
            }
            Attempt::Nothing => break,
            Attempt::Refused => {
                let known = fixer.rejected.len();
                let (next, progressed) = fixer.attempt_by_rule(state)?;
                state = next;
                if fixer.rejected.len() > known {
                    // Makes room for the fixes the refused rules crowded out
                    state = fixer.lint(state.text)?;
                } else if !progressed {
                    incomplete = true;
                    break;
                }
            }
        }
    }
    let rejected_rules: Vec<DiagnosticCode> = fixer.rejected.into_iter().collect();
    Ok(if state.text != source {
        FixOutcome::Fixed(Fixed {
            text: state.text,
            applied: fixer.applied,
            changes: fixer.changes,
            rejected_rules,
            incomplete,
        })
    } else if rejected_rules.is_empty() {
        FixOutcome::Unchanged
    } else {
        FixOutcome::Rejected { rejected_rules }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::{Rule, RuleId};
    use crate::{ConfigFile, Finding, LintConfig, LintContext, Span};

    fn change(old: Range<usize>, new: Range<usize>) -> Change {
        Change { old, new }
    }

    #[test]
    fn composed_changes_refer_to_the_original() {
        // "abcdef" -> "aXXbcdef" -> "aXXbdef" -> "Yef"
        let first = [change(1..1, 1..3)];
        let second = compose(&first, &[change(4..5, 4..4)]);
        assert_eq!(second, [change(1..1, 1..3), change(2..3, 4..4)]);
        let third = compose(&second, &[change(0..5, 0..1)]);
        assert_eq!(third, [change(0..4, 0..1)]);
        let apart = compose(&[change(0..1, 0..3)], &[change(5..6, 5..5)]);
        assert_eq!(apart, [change(0..1, 0..3), change(3..4, 5..5)]);
    }

    #[test]
    fn composing_many_changes_is_linear() {
        const COUNT: usize = 500_000;
        // Every change removes one byte of ten; the next ones remove another
        let first: Vec<Change> = (0..COUNT)
            .map(|i| change(10 * i + 1..10 * i + 2, 9 * i + 1..9 * i + 1))
            .collect();
        let second: Vec<Change> = (0..COUNT)
            .map(|i| change(9 * i + 5..9 * i + 6, 8 * i + 5..8 * i + 5))
            .collect();
        let composed = compose(&first, &second);
        assert_eq!(composed.len(), 2 * COUNT);
        assert_eq!(composed[0], change(1..2, 1..1));
        assert_eq!(composed[1], change(6..7, 5..5));
        let last = 10 * (COUNT - 1) + 6;
        let shifted = 8 * (COUNT - 1) + 5;
        assert_eq!(
            composed[2 * COUNT - 1],
            change(last..last + 1, shifted..shifted)
        );
    }

    fn fixed(yaml: &str, source: &str) -> FixOutcome {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), yaml).unwrap();
        let (config, _) = ConfigFile::load(file.path()).unwrap().into_parts();
        fix_source(&Linter::with_config(config), source, None).unwrap()
    }

    fn text_of(outcome: FixOutcome) -> String {
        match outcome {
            FixOutcome::Fixed(fixed) => fixed.text,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_file_without_documents_is_never_emptied() {
        let rejected = vec![DiagnosticCode::from(RuleName::EmptyLines)];
        assert_eq!(
            fix_source(&Linter::default(), "\n", None).unwrap(),
            FixOutcome::Rejected {
                rejected_rules: rejected.clone()
            }
        );
        // The trailing whitespace goes, the line breaks stay
        let outcome = fix_source(&Linter::default(), "  \n\n", None).unwrap();
        let FixOutcome::Fixed(fixed) = outcome else {
            panic!("{outcome:?}");
        };
        assert_eq!(fixed.text, "\n\n");
        assert_eq!(fixed.rejected_rules, rejected);
        for (source, expected) in [("# c   \n", "# c\n"), ("...   \n", "...\n")] {
            let outcome = fix_source(&Linter::default(), source, None).unwrap();
            assert_eq!(text_of(outcome), expected);
        }
    }

    #[test]
    fn boms_are_kept() {
        let outcome = fix_source(&Linter::default(), "\u{FEFF}a: 1  \n", None).unwrap();
        assert_eq!(text_of(outcome), "\u{FEFF}a: 1\n");
    }

    #[test]
    fn inserted_markers_follow_the_line_endings_of_the_file() {
        let yaml = "rules:\n  new-lines: disable\n  document-start:\n    present: true\n  \
                    document-end:\n    present: true\n";
        assert_eq!(text_of(fixed(yaml, "a: 1\r\n")), "---\r\na: 1\r\n...\r\n");
    }

    #[test]
    fn a_rule_that_would_change_the_data_is_dropped_and_the_rest_apply() {
        // Narrowing the gap after the hyphen detaches the second key from the item
        let yaml = "rules:\n  hyphens: enable\n  trailing-whitespace: enable\n";
        let outcome = fixed(yaml, "-   a: 1\n    b: 2\n- c   \n");
        let FixOutcome::Fixed(fixed) = outcome else {
            panic!("{outcome:?}");
        };
        assert_eq!(fixed.text, "-   a: 1\n    b: 2\n- c\n");
        assert_eq!(fixed.rejected_rules, [RuleName::Hyphens.into()]);
    }

    #[test]
    fn nothing_to_fix_is_unchanged_even_under_a_quiet_severity() {
        let linter = Linter::with_config(LintConfig::new().with_min_severity(Severity::Error));
        assert_eq!(
            fix_source(&linter, "a: 1\n", None).unwrap(),
            FixOutcome::Unchanged
        );
        assert_eq!(
            text_of(fix_source(&linter, "a: 1  \n", None).unwrap()),
            "a: 1\n"
        );
    }

    /// Reports every trailing space of the first line, and fixes one of them at a time.
    struct OneSpaceAtATime(crate::config::CustomRuleCode);

    impl crate::rules::LintRule for OneSpaceAtATime {
        fn id(&self) -> RuleId<'_> {
            RuleId::Custom(&self.0)
        }

        fn default_severity(&self) -> Severity {
            Severity::Warning
        }
    }

    impl crate::rules::SourceRule for OneSpaceAtATime {
        fn check_into(&self, context: &LintContext, _: &LintConfig, sink: &mut DiagnosticSink<'_>) {
            let lines = context.source_context();
            let Some(line) = context.source().lines().next() else {
                return;
            };
            for at in line.trim_end_matches(' ').len()..line.len() {
                let span = Span::new(
                    lines.offset_to_location(at),
                    lines.offset_to_location(at + 1),
                );
                let finding = Finding::new("space", span);
                sink.push(if at + 1 == line.len() {
                    finding.with_fix("remove it", span, None)
                } else {
                    finding
                });
            }
        }
    }

    #[test]
    fn fixing_stops_after_ten_passes_and_says_so() {
        let mut linter = Linter::empty(LintConfig::new());
        let code = crate::config::CustomRuleCode::new("one-space").unwrap();
        linter
            .add_rule(Rule::Source(Box::new(OneSpaceAtATime(code))))
            .unwrap();
        let source = format!("a: 1{}\n", " ".repeat(15));
        let FixOutcome::Fixed(fixed) = fix_source(&linter, &source, None).unwrap() else {
            panic!("nothing fixed");
        };
        assert_eq!(fixed.text, format!("a: 1{}\n", " ".repeat(5)));
        assert_eq!(fixed.applied, MAX_PASSES);
        assert!(fixed.incomplete);
    }

    /// Opens a text that has no `---` with one. No built-in rule does so without a document.
    struct StartMarker(crate::config::CustomRuleCode);

    impl crate::rules::LintRule for StartMarker {
        fn id(&self) -> RuleId<'_> {
            RuleId::Custom(&self.0)
        }

        fn default_severity(&self) -> Severity {
            Severity::Warning
        }
    }

    impl crate::rules::SourceRule for StartMarker {
        fn check_into(&self, context: &LintContext, _: &LintConfig, sink: &mut DiagnosticSink<'_>) {
            if context.source().starts_with("---") {
                return;
            }
            let start = context.source_context().offset_to_location(0);
            let span = Span::new(start, start);
            sink.push(Finding::new("no marker", span).with_fix(
                "add it",
                span,
                Some("---\n".to_owned()),
            ));
        }
    }

    #[test]
    fn a_text_without_documents_may_become_one_null_document() {
        let mut linter = Linter::empty(LintConfig::new());
        let code = crate::config::CustomRuleCode::new("start-marker").unwrap();
        linter
            .add_rule(Rule::Source(Box::new(StartMarker(code))))
            .unwrap();
        let outcome = fix_source(&linter, "# c\n", None).unwrap();
        assert_eq!(text_of(outcome), "---\n# c\n");
    }

    #[test]
    fn the_diagnostic_cap_does_not_limit_fixes() {
        let one = crate::config::MaxDiagnostics::new(std::num::NonZeroUsize::MIN);
        let linter = Linter::with_config(LintConfig::new().with_max_diagnostics(one));
        let outcome = fix_source(&linter, "b: 1\nb:   \na: 1   \n", None).unwrap();
        let FixOutcome::Fixed(fixed) = outcome else {
            panic!("{outcome:?}");
        };
        assert_eq!(fixed.text, "b: 1\nb:\na: 1\n");
        assert!(!fixed.incomplete);
    }

    #[test]
    fn fixing_again_changes_nothing() {
        let yaml = "rules:\n  document-start:\n    present: true\n  document-end:\n    \
                    present: true\n  comments: enable\n";
        let once = text_of(fixed(yaml, "  # d\t\n  z: 3 #e\r\n"));
        let again = fixed(yaml, &once);
        assert!(!matches!(again, FixOutcome::Fixed(_)), "{once:?} {again:?}");
    }

    #[test]
    fn trailing_whitespace_after_a_quoted_scalar_is_fixed() {
        let source = "a: \"x\"   \nb: 'y''z'  \n- \"q\\\"\"  \n";
        for line in source.split_inclusive('\n').take(2) {
            let outcome = fix_source(&Linter::default(), line, None).unwrap();
            assert_eq!(text_of(outcome), format!("{}\n", line.trim_end()));
        }
        let outcome = fix_source(
            &Linter::default(),
            "- \"q\\\"\"  \n- a: \"x\" # c  \n",
            None,
        );
        assert_eq!(text_of(outcome.unwrap()), "- \"q\\\"\"\n- a: \"x\"  # c\n");
        // Inside the quotes it is content
        let kept = fix_source(&Linter::default(), "a: \"x   \n  y\"\n", None).unwrap();
        assert_eq!(kept, FixOutcome::Unchanged);
    }
}
