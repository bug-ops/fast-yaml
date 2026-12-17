---
tags:
  - sdd
  - delta
created: 2026-12-17
status: merged
related:
  - "[[003-lint/spec]]"
---

# Delta: batch-lint-and-bindings (#850 #853 #844)

## ADDED

- **FR-097**: In batch mode THE SYSTEM SHALL write `github`, `parsable` and `sarif` reports file by file in path order through `ReportFormat::writer` (`ReportWriter::{write_file, finish}`), so memory does not grow with the size of the report, and SHALL print the failure lines of these formats on stderr in path order (#853).
- **FR-098**: THE SYSTEM SHALL buffer the batch report output, `json` included, so writing a report does not cost one system call per token (#850).

## MODIFIED

### FR-008

- Old: THE SYSTEM SHOULD expose a metadata-only `LintRule` trait (`id() -> RuleId`, `default_severity`; there is no `name` or `description`), the `SourceRule` (`check(context, config) -> Vec<Finding>`) and `DocumentRule` (`check(context, LintDocument { value, first_line: OneBased }, config) -> Vec<Finding>`) traits, each with a provided `diagnose` that returns diagnostics as the linter does, and `Linter::add_rule(Rule) -> Result<_, DuplicateRule>` so that embedders can register custom rules, configured via `LintConfig::custom_rules`; a rule with an id that is already registered SHALL be rejected.
- New: THE SYSTEM SHOULD expose a metadata-only `LintRule` trait (`id() -> RuleId`, `default_severity`; there is no `name` or `description`), the `SourceRule` (`check(context, config) -> Vec<Finding>`) and `DocumentRule` (`check(context, LintDocument { value, first_line: OneBased }, config) -> Vec<Finding>`) traits, each with a provided `diagnose` that returns diagnostics as the linter does, and `Linter::add_rule(Rule) -> Result<_, DuplicateRule>` so that embedders can register custom rules, configured via `LintConfig::custom_rules`; a rule with an id that is already registered SHALL be rejected. A `DocumentRule` is not called for a stream that holds no document ([[001-parse-validate/spec]] FR-057).

### FR-033

- Old: `--format sarif` SHALL print one SARIF 2.1.0 log (`runs[0].tool.driver` = `fast-yaml-linter` + crate version, `rules` = ids of codes seen, results with `ruleId`, `level` error/warning/note, `physicalLocation` with `file://` URI and region). Output SHALL validate against the SARIF 2.1.0 schema.
- New: `--format sarif` SHALL print one SARIF 2.1.0 log (`runs[0].tool.driver` = `fast-yaml-linter` + crate version, `rules` = ids of codes seen, results with `ruleId`, `level` error/warning/note, `physicalLocation` with `file://` URI and region). `runs[0]` lists `results` before `tool`, because results are written as files finish. Output SHALL validate against the SARIF 2.1.0 schema.

## REMOVED

None.

## Deviations

- SARIF `results` precede `tool`, and failure lines of report formats print in path order (breaking; planned).
