//! Bounded collection of the diagnostics of one lint run.
//!
//! Rules push findings as they produce them, so the memory held for diagnostics depends on the
//! configured cap and the number of distinct codes, never on the number of findings.

use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

use crate::config::MaxDiagnostics;
use crate::directives::Directives;
use crate::rules::LintRule;
use crate::{Diagnostic, DiagnosticBuilder, DiagnosticCode, Finding, LintConfig, Location};
use crate::{Severity, Span};

/// Where a diagnostic sorts: by position, then by rule, then by the order it was found in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    start: Location,
    rule: usize,
    sequence: usize,
}

#[derive(Debug)]
struct Kept {
    key: Key,
    diagnostic: Diagnostic,
}

impl PartialEq for Kept {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for Kept {}

impl PartialOrd for Kept {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Kept {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.key.cmp(&other.key)
    }
}

/// The rule whose findings are being collected.
#[derive(Debug)]
struct Current {
    code: DiagnosticCode,
    severity: Severity,
    order: usize,
    admitted: usize,
}

/// Exact number of unsuppressed diagnostics per code and severity, the ones past the cap or
/// below the minimum severity included.
pub type Totals = BTreeMap<(DiagnosticCode, Severity), usize>;

/// Which diagnostics a sink keeps; all of them are counted.
#[derive(Debug)]
pub enum Retention {
    Every,
    /// Only the ones with a fix that may be applied, of rules not in the set.
    SafeFixes(BTreeSet<DiagnosticCode>),
}

/// The diagnostics left out by the cap.
#[derive(Debug, Default)]
struct Omitted {
    by_severity: [usize; 4],
    first: Option<(Key, Span)>,
}

impl Omitted {
    fn record(&mut self, key: Key, severity: Severity, span: Span) {
        if let Some(count) = self.by_severity.get_mut(severity as usize) {
            *count += 1;
        }
        if self.first.is_none_or(|(first, _)| key < first) {
            self.first = Some((key, span));
        }
    }

    /// The `diagnostic-limit` diagnostic standing for the omitted ones, or `None` if there are
    /// none.
    ///
    /// It has the highest omitted severity, so an omitted error still shows as an error.
    fn summary(&self, limit: MaxDiagnostics) -> Option<Diagnostic> {
        let (_, span) = self.first?;
        let mut total = 0;
        let mut highest = Severity::Hint;
        let mut breakdown = Vec::new();
        for (severity, noun) in [
            (Severity::Error, "error"),
            (Severity::Warning, "warning"),
            (Severity::Info, "info"),
            (Severity::Hint, "hint"),
        ] {
            let count = self
                .by_severity
                .get(severity as usize)
                .copied()
                .unwrap_or_default();
            if count > 0 {
                total += count;
                highest = highest.max(severity);
                breakdown.push(format!("{count} {noun}{}", plural(count)));
            }
        }
        Some(
            DiagnosticBuilder::new(
                DiagnosticCode::DiagnosticLimit,
                highest,
                format!(
                    "output truncated: {total} more diagnostic{} not shown ({}); limit is {limit} per file",
                    plural(total),
                    breakdown.join(", "),
                ),
                span,
            )
            .build_without_excerpt(),
        )
    }
}

const fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}

/// Collects what a rule finds, keeping the first diagnostics by position up to the cap.
///
/// A rule receives the sink from the [`Linter`](crate::Linter), which has set the code and
/// severity of that rule, and pushes each [`Finding`] as soon as it has it. Findings that an
/// inline directive suppresses are discarded; the ones past the cap are only counted, and the
/// run ends with one `diagnostic-limit` summary.
///
/// # Examples
///
/// ```
/// use fast_yaml_linter::{DiagnosticSink, Finding, LintConfig, LintContext, Linter, Severity};
/// use fast_yaml_linter::config::CustomRuleCode;
/// use fast_yaml_linter::rules::{LintRule, Rule, RuleId, SourceRule};
///
/// struct Flags(CustomRuleCode);
///
/// impl LintRule for Flags {
///     fn id(&self) -> RuleId<'_> {
///         RuleId::Custom(&self.0)
///     }
///     fn default_severity(&self) -> Severity {
///         Severity::Warning
///     }
/// }
///
/// impl SourceRule for Flags {
///     fn check_into(&self, context: &LintContext, _: &LintConfig, sink: &mut DiagnosticSink<'_>) {
///         let source = context.source_context();
///         let span = fast_yaml_linter::Span::new(
///             source.offset_to_location(0),
///             source.offset_to_location(1),
///         );
///         sink.push(Finding::new("flagged", span));
///     }
/// }
///
/// let mut linter = Linter::empty(LintConfig::default());
/// linter.add_rule(Rule::Source(Box::new(Flags(CustomRuleCode::new("flags").unwrap())))).unwrap();
/// assert_eq!(linter.lint("a: 1\n").unwrap().len(), 1);
/// ```
#[derive(Debug)]
pub struct DiagnosticSink<'a> {
    limit: usize,
    min_severity: Severity,
    retention: Retention,
    directives: Option<&'a Directives>,
    current: Current,
    kept: BinaryHeap<Kept>,
    totals: Totals,
    omitted: Omitted,
    sequence: usize,
}

impl<'a> DiagnosticSink<'a> {
    /// A sink that keeps at most `limit` diagnostics, all at or above `min_severity`.
    pub(crate) fn new(limit: usize, min_severity: Severity) -> Self {
        Self {
            limit,
            min_severity,
            retention: Retention::Every,
            directives: None,
            current: Current {
                code: DiagnosticCode::Syntax,
                severity: Severity::Error,
                order: 0,
                admitted: 0,
            },
            kept: BinaryHeap::new(),
            totals: Totals::new(),
            omitted: Omitted::default(),
            sequence: 0,
        }
    }

    /// Narrows what is kept to `retention`.
    pub(crate) fn retaining(mut self, retention: Retention) -> Self {
        self.retention = retention;
        self
    }

    /// A sink that keeps everything.
    pub(crate) fn unbounded() -> Self {
        Self::new(usize::MAX, Severity::Hint)
    }

    /// Makes the findings that follow those of `rule`, which sorts at `order` among equal
    /// positions.
    pub(crate) fn begin<R: LintRule + ?Sized>(
        &mut self,
        rule: &R,
        config: &LintConfig,
        order: usize,
    ) {
        self.flush_count();
        let id = rule.id();
        self.current = Current {
            code: DiagnosticCode::from(id),
            severity: config.severity_for(id, rule.default_severity()),
            order,
            admitted: 0,
        };
    }

    /// Suppresses the findings pushed from here on as `directives` say.
    pub(crate) const fn set_directives(&mut self, directives: &'a Directives) {
        self.directives = Some(directives);
    }

    /// Adds a finding of the rule being checked.
    pub fn push(&mut self, finding: Finding) {
        self.push_with(finding.span(), finding.is_fixable(), || finding);
    }

    /// [`push`](Self::push) that builds the finding at `span` only if it is kept, so that
    /// counting a finding costs no message.
    pub(crate) fn push_with(&mut self, span: Span, fixable: bool, make: impl FnOnce() -> Finding) {
        let Current {
            ref code,
            severity,
            order,
            ..
        } = self.current;
        if self
            .directives
            .is_some_and(|directives| directives.suppresses(code, span.start.line()))
        {
            return;
        }
        self.current.admitted += 1;
        let wanted = match &self.retention {
            Retention::Every => true,
            Retention::SafeFixes(rejected) => fixable && !rejected.contains(code),
        };
        if severity < self.min_severity || !wanted {
            return;
        }
        let key = Key {
            start: span.start,
            rule: order,
            sequence: self.sequence,
        };
        self.sequence += 1;
        if self.kept.len() >= self.limit {
            match self.kept.peek() {
                Some(last) if key < last.key => {}
                _ => {
                    self.omitted.record(key, severity, span);
                    return;
                }
            }
            if let Some(Kept { key, diagnostic }) = self.kept.pop() {
                self.omitted
                    .record(key, diagnostic.severity, diagnostic.span);
            }
        }
        let diagnostic = make().into_diagnostic(self.current.code.clone(), severity);
        self.kept.push(Kept { key, diagnostic });
    }

    fn flush_count(&mut self) {
        if self.current.admitted > 0 {
            *self
                .totals
                .entry((self.current.code.clone(), self.current.severity))
                .or_default() += self.current.admitted;
            self.current.admitted = 0;
        }
    }

    /// The kept diagnostics in order, followed by the summary of the rest, and the exact totals.
    pub(crate) fn finish(mut self) -> (Vec<Diagnostic>, Totals) {
        self.flush_count();
        let mut diagnostics: Vec<Diagnostic> = self
            .kept
            .into_sorted_vec()
            .into_iter()
            .map(|kept| kept.diagnostic)
            .collect();
        if let Some(limit) = std::num::NonZeroUsize::new(self.limit) {
            diagnostics.extend(self.omitted.summary(MaxDiagnostics::new(limit)));
        }
        (diagnostics, self.totals)
    }
}

impl Extend<Finding> for DiagnosticSink<'_> {
    fn extend<T: IntoIterator<Item = Finding>>(&mut self, findings: T) {
        for finding in findings {
            self.push(finding);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::RuleName;
    use crate::rules::DuplicateKeysRule;

    fn finding(line: usize, message: &'static str) -> Finding {
        let at = |column| Location::try_new(line, column, line).unwrap();
        Finding::new(message, Span::new(at(1), at(2)))
    }

    fn sink(limit: usize) -> DiagnosticSink<'static> {
        let mut sink = DiagnosticSink::new(limit, Severity::Hint);
        sink.begin(&DuplicateKeysRule, &LintConfig::default(), 0);
        sink
    }

    #[test]
    fn keeps_the_earliest_positions_and_summarizes_the_rest() {
        let mut sink = sink(2);
        sink.extend([5, 1, 4, 2, 3].map(|line| finding(line, "m")));
        let (found, totals) = sink.finish();
        let lines: Vec<_> = found.iter().map(|d| d.span.start.line().get()).collect();
        assert_eq!(lines, [1, 2, 3]);
        assert_eq!(found[2].code, DiagnosticCode::DiagnosticLimit);
        assert_eq!(
            found[2].message,
            "output truncated: 3 more diagnostics not shown (3 errors); limit is 2 per file"
        );
        assert_eq!(totals[&(RuleName::DuplicateKey.into(), Severity::Error)], 5);
    }

    #[test]
    fn equal_positions_follow_rule_order_then_push_order() {
        let mut sink = sink(3);
        let config = LintConfig::default();
        sink.begin(&DuplicateKeysRule, &config, 1);
        sink.push(finding(1, "late rule"));
        sink.begin(&DuplicateKeysRule, &config, 0);
        sink.push(finding(1, "first"));
        sink.push(finding(1, "second"));
        let (found, _) = sink.finish();
        let messages: Vec<_> = found.iter().map(|d| d.message.as_ref()).collect();
        assert_eq!(messages, ["first", "second", "late rule"]);
    }

    #[test]
    fn a_sink_within_the_cap_adds_no_summary() {
        let mut sink = sink(1);
        sink.push(finding(1, "m"));
        assert_eq!(sink.finish().0.len(), 1);
    }

    #[test]
    fn the_summary_counts_every_severity_and_takes_the_highest() {
        let mut omitted = Omitted::default();
        let span = finding(1, "m").span();
        let severities = [
            Severity::Info,
            Severity::Hint,
            Severity::Error,
            Severity::Hint,
        ];
        for (sequence, severity) in severities.into_iter().enumerate() {
            let key = Key {
                start: span.start,
                rule: 0,
                sequence,
            };
            omitted.record(key, severity, span);
        }
        let limit = MaxDiagnostics::new(std::num::NonZeroUsize::MIN);
        let summary = omitted.summary(limit).unwrap();
        assert_eq!(summary.severity, Severity::Error);
        assert_eq!(
            summary.message,
            "output truncated: 4 more diagnostics not shown (1 error, 1 info, 2 hints); limit is 1 per file"
        );
    }

    #[test]
    fn severities_below_the_minimum_are_counted_but_neither_kept_nor_summarized() {
        let mut sink = DiagnosticSink::new(0, Severity::Error);
        let config = LintConfig::default();
        sink.begin(&crate::rules::TrailingWhitespaceRule, &config, 0);
        sink.push(finding(1, "m"));
        let (found, totals) = sink.finish();
        assert_eq!(found, []);
        assert_eq!(
            totals[&(RuleName::TrailingWhitespace.into(), Severity::Hint)],
            1
        );
    }
}
