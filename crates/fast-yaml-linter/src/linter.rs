//! Main linter engine and configuration.

use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::path::Path;
#[cfg(feature = "schema")]
use std::sync::Arc;

#[cfg(feature = "schema")]
use crate::Schema;
use crate::config::{
    CanonicalPath, CustomRuleCode, IndentSize, IndentSpaces, MaxDiagnostics, MaxLintNodes,
    NoOptions, RuleName, RuleSettings, RulesConfig,
};
use crate::directives::Directives;
use crate::rules::{DuplicateRule, LintDirectiveRule, LintDocument, MarkerPresence, Rule, RuleId};
use crate::scan::{ScanCollector, ScanNeeds, lint_load_options};
use crate::sink::{DiagnosticSink, Totals};
use crate::units::UnitBudget;
use crate::{Diagnostic, LintContext, LintSource, Severity, rules::RuleRegistry};
use fast_yaml_core::limits::{InputTooLarge, MaxInputBytes, ParseLimits, StreamBudget};
use fast_yaml_core::{OneBased, Parser};

/// Configuration for the linter.
///
/// Holds the typed settings of every built-in rule plus the enablement and severity of
/// custom rules added with [`Linter::add_rule`].
///
/// # Examples
///
/// ```
/// use fast_yaml_linter::LintConfig;
///
/// let config = LintConfig::default();
/// assert_eq!(config.rules.line_length.options.max.map(|max| max.get()), Some(80));
/// assert_eq!(config.rules.indentation.options.indent_size().get(), 2);
/// ```
#[derive(Debug, Clone)]
pub struct LintConfig {
    /// Settings of the built-in rules.
    pub rules: RulesConfig,
    /// Settings of custom rules by code.
    pub custom_rules: HashMap<CustomRuleCode, RuleSettings<NoOptions>>,
    /// Resource limits applied when parsing the source.
    pub parse_limits: ParseLimits,
    /// Largest source accepted for linting; bounds work on oversized input, not memory.
    pub max_input_bytes: MaxInputBytes,
    /// Most diagnostics returned per source; the rest are counted in one `diagnostic-limit`
    /// summary. Bounds the memory held for diagnostics.
    pub max_diagnostics: MaxDiagnostics,
    /// Diagnostics below this severity are neither returned nor counted in the
    /// `diagnostic-limit` summary.
    pub min_severity: Severity,
    /// Most lint units a source may need; bounds the memory one lint holds.
    pub max_nodes: MaxLintNodes,
    /// The JSON Schema the documents are validated against by the `schema` rule.
    #[cfg(feature = "schema")]
    pub schema: Option<Arc<Schema>>,
}

impl Default for LintConfig {
    fn default() -> Self {
        Self {
            rules: RulesConfig::default(),
            custom_rules: HashMap::new(),
            parse_limits: ParseLimits::default(),
            max_input_bytes: MaxInputBytes::default(),
            max_diagnostics: MaxDiagnostics::DEFAULT,
            min_severity: Severity::Hint,
            max_nodes: MaxLintNodes::DEFAULT,
            #[cfg(feature = "schema")]
            schema: None,
        }
    }
}

impl LintConfig {
    /// Creates a new configuration with default values.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_linter::LintConfig;
    ///
    /// let config = LintConfig::new();
    /// assert!(config.rules.line_length.enabled);
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the maximum line length (`None` removes the limit).
    ///
    /// Does not change whether the rule is enabled.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::num::NonZeroUsize;
    /// use fast_yaml_linter::LintConfig;
    ///
    /// let config = LintConfig::new().with_max_line_length(NonZeroUsize::new(120));
    /// assert_eq!(config.rules.line_length.options.max, NonZeroUsize::new(120));
    /// ```
    #[must_use]
    pub const fn with_max_line_length(mut self, max: Option<NonZeroUsize>) -> Self {
        self.rules.line_length.options.max = max;
        self
    }

    /// Sets the expected indentation size.
    ///
    /// Replaces a width chosen earlier, including `spaces` from a `rules` patch, so the last
    /// call wins.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_linter::LintConfig;
    /// use fast_yaml_linter::config::IndentSize;
    ///
    /// let config = LintConfig::new().with_indent_size(IndentSize::try_from(4u64).unwrap());
    /// assert_eq!(config.rules.indentation.options.indent_size().get(), 4);
    /// ```
    #[must_use]
    pub const fn with_indent_size(mut self, size: IndentSize) -> Self {
        self.rules.indentation.options.spaces = Some(IndentSpaces::Fixed(size));
        self
    }

    /// Sets whether the document start marker (`---`) is required, forbidden or allowed.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_linter::LintConfig;
    /// use fast_yaml_linter::rules::MarkerPresence;
    ///
    /// let config = LintConfig::new().with_document_start(MarkerPresence::Required);
    /// assert_eq!(
    ///     config.rules.document_start.options.present,
    ///     MarkerPresence::Required
    /// );
    /// ```
    #[must_use]
    pub const fn with_document_start(mut self, presence: MarkerPresence) -> Self {
        self.rules.document_start.options.present = presence;
        self
    }

    /// Sets the parser resource limits.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_core::limits::{MaxDepth, ParseLimits};
    /// use fast_yaml_linter::{LintConfig, Linter};
    ///
    /// let limits = ParseLimits { max_depth: MaxDepth::new(2).unwrap(), ..ParseLimits::default() };
    /// let linter = Linter::with_config(LintConfig::new().with_parse_limits(limits));
    /// assert!(linter.lint("[[[1]]]").is_err());
    /// ```
    #[must_use]
    pub const fn with_parse_limits(mut self, limits: ParseLimits) -> Self {
        self.parse_limits = limits;
        self
    }

    /// Resolves `path` for per-rule `ignore` matching, or `None` when no rule has `ignore`.
    ///
    /// The file system is only consulted when a pattern can match, so a path that does not
    /// exist (or an empty one) is fine for a source that is already in memory.
    ///
    /// # Errors
    ///
    /// Returns the I/O error of [`CanonicalPath::new`] when a rule has `ignore` and neither
    /// the path nor its directory can be resolved.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::path::Path;
    /// use fast_yaml_linter::LintConfig;
    ///
    /// let config = LintConfig::new();
    /// assert!(config.matching_path(Path::new("no-such-dir/a.yaml")).unwrap().is_none());
    /// ```
    pub fn matching_path(&self, path: &Path) -> std::io::Result<Option<CanonicalPath>> {
        if self.rules.has_ignore() {
            CanonicalPath::new(path).map(Some)
        } else {
            Ok(None)
        }
    }

    /// Sets the largest source, in bytes, accepted for linting.
    ///
    /// Bounds the work done on oversized input. The source is already in memory when the
    /// check runs, so this is not a memory bound.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_core::limits::MaxInputBytes;
    /// use fast_yaml_linter::{LintConfig, Linter};
    ///
    /// let max = MaxInputBytes::new(8).unwrap();
    /// let linter = Linter::with_config(LintConfig::new().with_max_input_bytes(max));
    /// assert!(linter.lint("a: 1\n").is_ok());
    /// assert!(linter.lint("a: 1\nb: 2\n").is_err());
    /// ```
    #[must_use]
    pub const fn with_max_input_bytes(mut self, max: MaxInputBytes) -> Self {
        self.max_input_bytes = max;
        self
    }

    /// Sets how many diagnostics are returned per source, 10 000 by default.
    ///
    /// The first ones by position are kept and one `diagnostic-limit` summary counts the rest.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_linter::config::MaxDiagnostics;
    /// use fast_yaml_linter::{LintConfig, Linter};
    ///
    /// let max: MaxDiagnostics = "1".parse().unwrap();
    /// let linter = Linter::with_config(LintConfig::new().with_max_diagnostics(max));
    /// let found = linter.lint("a: 1 \nb: 2 \n").unwrap();
    /// assert_eq!(found.len(), 2);
    /// assert_eq!(found[1].code.as_str(), "diagnostic-limit");
    /// ```
    #[must_use]
    pub const fn with_max_diagnostics(mut self, max: MaxDiagnostics) -> Self {
        self.max_diagnostics = max;
        self
    }

    /// Sets the most lint units a source may need; a source over it fails with
    /// [`LintError::TooManyNodes`].
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_linter::config::MaxLintNodes;
    /// use fast_yaml_linter::{LintConfig, LintError, Linter};
    /// use std::assert_matches;
    ///
    /// let max: MaxLintNodes = "10".parse().unwrap();
    /// let linter = Linter::with_config(LintConfig::new().with_max_nodes(max));
    /// let error = linter.lint(&"- 1\n".repeat(100)).unwrap_err();
    /// assert_matches!(error, LintError::TooManyNodes { .. });
    /// ```
    #[must_use]
    pub const fn with_max_nodes(mut self, max: MaxLintNodes) -> Self {
        self.max_nodes = max;
        self
    }

    /// Sets the schema the documents are validated against. It is shared, so one compiled
    /// schema serves every file of a run.
    ///
    /// # Examples
    ///
    /// See [`Schema::load`].
    #[cfg(feature = "schema")]
    #[must_use]
    pub fn with_schema(mut self, schema: Arc<Schema>) -> Self {
        self.schema = Some(schema);
        self
    }

    /// Sets the lowest severity that is reported; [`Severity::Hint`] by default.
    ///
    /// Lower ones are dropped before the cap of [`with_max_diagnostics`](Self::with_max_diagnostics)
    /// applies, so they never crowd out the ones asked for.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_linter::{LintConfig, Linter, Severity};
    ///
    /// let config = LintConfig::new().with_min_severity(Severity::Error);
    /// assert!(Linter::with_config(config).lint("a: 1 \n").unwrap().is_empty());
    /// ```
    #[must_use]
    pub const fn with_min_severity(mut self, severity: Severity) -> Self {
        self.min_severity = severity;
        self
    }

    /// Sets whether the document end marker (`...`) is required or merely allowed.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_linter::LintConfig;
    /// use fast_yaml_linter::rules::MarkerPresence;
    ///
    /// let config = LintConfig::new().with_document_end(MarkerPresence::Required);
    /// assert_eq!(config.rules.document_end.options.present, MarkerPresence::Required);
    /// ```
    #[must_use]
    pub const fn with_document_end(mut self, presence: MarkerPresence) -> Self {
        self.rules.document_end.options.present = presence;
        self
    }

    /// Disables a built-in rule.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_linter::LintConfig;
    /// use fast_yaml_linter::config::RuleName;
    /// use fast_yaml_linter::rules::RuleId;
    ///
    /// let config = LintConfig::new().with_disabled_rule(RuleName::LineLength);
    /// assert!(!config.is_rule_enabled(RuleId::BuiltIn(RuleName::LineLength)));
    /// assert!(config.is_rule_enabled(RuleId::BuiltIn(RuleName::DuplicateKey)));
    /// ```
    #[must_use]
    pub const fn with_disabled_rule(mut self, rule: RuleName) -> Self {
        self.rules.set_enabled(rule, false);
        self
    }

    /// Sets the enablement and severity of a custom rule.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_linter::{LintConfig, Severity};
    /// use fast_yaml_linter::config::{CustomRuleCode, NoOptions, RuleSettings};
    /// use fast_yaml_linter::rules::RuleId;
    ///
    /// let settings = RuleSettings::<NoOptions> {
    ///     enabled: false,
    ///     severity: Some(Severity::Error),
    ///     ..RuleSettings::default()
    /// };
    /// let code = CustomRuleCode::new("my-rule").unwrap();
    /// let config = LintConfig::new().with_custom_rule(code.clone(), settings);
    /// assert!(!config.is_rule_enabled(RuleId::Custom(&code)));
    /// assert_eq!(config.severity_for(RuleId::Custom(&code), Severity::Hint), Severity::Error);
    /// ```
    #[must_use]
    pub fn with_custom_rule(
        mut self,
        code: CustomRuleCode,
        settings: RuleSettings<NoOptions>,
    ) -> Self {
        self.custom_rules.insert(code, settings);
        self
    }

    /// Returns whether the rule is enabled.
    ///
    /// Built-in rules are looked up by [`RuleName`], custom rules by their code; a custom rule
    /// without settings is enabled.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_linter::LintConfig;
    /// use fast_yaml_linter::config::RuleName;
    /// use fast_yaml_linter::rules::RuleId;
    ///
    /// let config = LintConfig::new().with_disabled_rule(RuleName::LineLength);
    /// assert!(!config.is_rule_enabled(RuleId::BuiltIn(RuleName::LineLength)));
    /// assert!(config.is_rule_enabled(RuleId::BuiltIn(RuleName::DuplicateKey)));
    /// ```
    #[must_use]
    pub fn is_rule_enabled(&self, id: RuleId<'_>) -> bool {
        match id {
            RuleId::BuiltIn(name) => self.rules.is_enabled(name),
            RuleId::Custom(code) => self
                .custom_rules
                .get(code)
                .is_none_or(|settings| settings.enabled),
        }
    }

    /// Returns the configured severity of a rule, or `default` when none is set.
    ///
    /// Built-in rules are resolved through [`RulesConfig`], custom rules through
    /// [`LintConfig::custom_rules`]. [`Linter`] calls this with the id of the rule that returned
    /// a finding, so a rule never resolves its own severity.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_linter::{LintConfig, Severity};
    /// use fast_yaml_linter::config::CustomRuleCode;
    /// use fast_yaml_linter::rules::RuleId;
    ///
    /// let config = LintConfig::new();
    /// let code = CustomRuleCode::new("my-rule").unwrap();
    /// assert_eq!(config.severity_for(RuleId::Custom(&code), Severity::Info), Severity::Info);
    /// ```
    #[must_use]
    pub fn severity_for(&self, id: RuleId<'_>, default: Severity) -> Severity {
        match id {
            RuleId::BuiltIn(name) => self.rules.severity(name).unwrap_or(default),
            RuleId::Custom(code) => self
                .custom_rules
                .get(code)
                .map_or(default, |settings| settings.severity_or(default)),
        }
    }

    /// Returns whether the built-in rule runs for the file at `path`, or for a source without
    /// a path.
    ///
    /// A rule runs when it is enabled and its own `ignore` patterns do not match `path`. With
    /// no path nothing is ignored, as in yamllint for standard input.
    #[must_use]
    pub fn is_active(&self, name: RuleName, path: Option<&CanonicalPath>) -> bool {
        self.rules.is_enabled(name) && path.is_none_or(|path| !self.rules.is_ignored(name, path))
    }

    /// Like [`LintConfig::is_active`] for a registered rule, which may be a custom one.
    fn is_rule_active(&self, id: RuleId<'_>, path: Option<&CanonicalPath>) -> bool {
        match id {
            RuleId::BuiltIn(name) => self.is_active(name, path),
            RuleId::Custom(_) => self.is_rule_enabled(id),
        }
    }
}

/// The main linter.
///
/// Orchestrates the linting process by parsing YAML source,
/// running enabled rules, and collecting diagnostics.
///
/// # Examples
///
/// ```
/// use fast_yaml_linter::Linter;
///
/// let yaml = "name: value\nage: 30";
/// let linter = Linter::default();
/// let diagnostics = linter.lint(yaml).unwrap();
/// ```
pub struct Linter {
    config: LintConfig,
    registry: RuleRegistry,
}

impl Linter {
    /// Creates a linter that runs the built-in rules with `config`.
    ///
    /// [`Linter::default`] is the same with the default configuration.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_linter::{Linter, LintConfig};
    /// use fast_yaml_linter::config::IndentSize;
    ///
    /// let config = LintConfig::new().with_indent_size(IndentSize::try_from(4u64).unwrap());
    /// let linter = Linter::with_config(config);
    /// assert!(!linter.registry().rules().is_empty());
    /// ```
    #[must_use]
    pub fn with_config(config: LintConfig) -> Self {
        Self {
            config,
            registry: Self::default_registry(),
        }
    }

    /// The built-in rules and those of the enabled cargo features.
    fn default_registry() -> RuleRegistry {
        #[cfg_attr(
            not(feature = "schema"),
            expect(unused_mut, reason = "only the `schema` rule is appended")
        )]
        let mut registry = RuleRegistry::with_default_rules();
        #[cfg(feature = "schema")]
        registry.append_schema_rule();
        registry
    }

    /// Creates a linter with no rules; only those added with [`Linter::add_rule`] run.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_linter::{Linter, LintConfig};
    ///
    /// let linter = Linter::empty(LintConfig::default());
    /// assert!(linter.registry().rules().is_empty());
    /// ```
    #[must_use]
    pub const fn empty(config: LintConfig) -> Self {
        Self {
            config,
            registry: RuleRegistry::new(),
        }
    }

    /// Adds a custom rule.
    ///
    /// # Errors
    ///
    /// Returns [`DuplicateRule`] when a rule with the same id is already registered; the
    /// built-in rules are registered by [`Linter::with_config`] and [`Linter::default`].
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_linter::{LintConfig, Linter};
    /// use fast_yaml_linter::rules::{DuplicateKeysRule, Rule};
    ///
    /// let mut linter = Linter::empty(LintConfig::default());
    /// linter.add_rule(Rule::Source(Box::new(DuplicateKeysRule))).unwrap();
    /// assert!(linter.add_rule(Rule::Source(Box::new(DuplicateKeysRule))).is_err());
    /// ```
    pub fn add_rule(&mut self, rule: Rule) -> Result<&mut Self, DuplicateRule> {
        self.registry.add(rule)?;
        Ok(self)
    }

    /// Lints YAML source code.
    ///
    /// Parses the source and runs all enabled rules, then applies inline suppression
    /// directives (`# fy: disable`, `# fy: enable`, `# fy: disable-line`, `# fy: disable-file`,
    /// also spelled `# yamllint ...`). Problems in directives are reported as `lint-directive`
    /// diagnostics.
    ///
    /// Every location (line, column, byte offset, suggestion spans) refers to `source` with
    /// document-prefix BOMs removed, the same text the parser reports syntax errors against; use
    /// [`NormalizedInput::original_offset`](fast_yaml_core::NormalizedInput::original_offset) to map an offset back to `source`.
    ///
    /// # Errors
    ///
    /// Returns `LintError::InputTooLarge` if `source` exceeds [`LintConfig::max_input_bytes`],
    /// and `LintError::ParseError` if the YAML cannot be parsed.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_linter::Linter;
    ///
    /// let yaml = "name: John\nage: 30";
    /// let linter = Linter::default();
    /// let diagnostics = linter.lint(yaml).unwrap();
    /// ```
    pub fn lint(&self, source: &str) -> Result<Vec<Diagnostic>, LintError> {
        self.lint_source(&self.source(source)?)
    }

    /// Lints the source of the file at `path`, skipping the rules whose own `ignore` patterns
    /// match it.
    ///
    /// Otherwise like [`Linter::lint`]. Per-rule `ignore` and `ignore-from-file` come from the
    /// config file, or from [`RulesConfig::apply_at`].
    ///
    /// # Errors
    ///
    /// Same as [`Linter::lint`].
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_linter::config::{CanonicalPath, RulesConfig};
    /// use fast_yaml_linter::{LintConfig, Linter};
    ///
    /// let dir = std::env::temp_dir().canonicalize().unwrap();
    /// let mut rules = RulesConfig::default();
    /// let yaml = "trailing-whitespace: {ignore: 'generated/'}";
    /// rules.apply_at(serde_norway::Deserializer::from_str(yaml), &dir).unwrap();
    /// let linter = Linter::with_config(LintConfig { rules, ..LintConfig::default() });
    ///
    /// let source = "a: 1 \n";
    /// let kept = CanonicalPath::assume_canonical(dir.join("src/a.yaml"));
    /// let skipped = CanonicalPath::assume_canonical(dir.join("generated/a.yaml"));
    /// assert!(linter.lint_file(source, &kept).unwrap().iter().any(|d| d.code.as_str() == "trailing-whitespace"));
    /// assert!(linter.lint_file(source, &skipped).unwrap().iter().all(|d| d.code.as_str() != "trailing-whitespace"));
    /// ```
    pub fn lint_file(
        &self,
        source: &str,
        path: &CanonicalPath,
    ) -> Result<Vec<Diagnostic>, LintError> {
        self.lint_source_file(&self.source(source)?, path)
    }

    /// Validates `raw` for linting: checks [`LintConfig::max_input_bytes`] first, then strips
    /// prefix byte order marks.
    ///
    /// # Errors
    ///
    /// Returns `LintError::InputTooLarge` if `raw` exceeds the configured limit, and
    /// `LintError::ParseError` if it contains a character YAML does not allow.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_linter::Linter;
    ///
    /// let linter = Linter::default();
    /// let source = linter.source("a: 1\n").unwrap();
    /// assert!(linter.lint_source(&source).is_ok());
    /// ```
    pub fn source<'a>(&self, raw: &'a str) -> Result<LintSource<'a>, LintError> {
        self.config.max_input_bytes.check(raw.len())?;
        LintSource::new(raw)
    }

    /// Lints source text that is already validated.
    ///
    /// Use this with [`LintSource`] when the caller also prints excerpts of the text, so the
    /// input is validated and stripped of byte order marks once.
    ///
    /// # Errors
    ///
    /// Same as [`Linter::lint`].
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_linter::{LintSource, Linter};
    ///
    /// let source = LintSource::new("name: John\n").unwrap();
    /// let diagnostics = Linter::default().lint_source(&source).unwrap();
    /// ```
    pub fn lint_source(&self, input: &LintSource<'_>) -> Result<Vec<Diagnostic>, LintError> {
        self.run(input, None).map(|(diagnostics, _)| diagnostics)
    }

    /// Lints source text that is already validated, as the file at `path`.
    ///
    /// The [`LintSource`] counterpart of [`Linter::lint_file`].
    ///
    /// # Errors
    ///
    /// Same as [`Linter::lint`].
    pub fn lint_source_file(
        &self,
        input: &LintSource<'_>,
        path: &CanonicalPath,
    ) -> Result<Vec<Diagnostic>, LintError> {
        self.run(input, Some(path))
            .map(|(diagnostics, _)| diagnostics)
    }

    fn run(
        &self,
        input: &LintSource<'_>,
        path: Option<&CanonicalPath>,
    ) -> Result<(Vec<Diagnostic>, Totals), LintError> {
        let sink = DiagnosticSink::new(self.config.max_diagnostics.get(), self.config.min_severity);
        self.run_into(input, path, sink)
    }

    /// [`Linter::run`], collecting into `sink`.
    pub(crate) fn run_into(
        &self,
        input: &LintSource<'_>,
        path: Option<&CanonicalPath>,
        sink: DiagnosticSink<'static>,
    ) -> Result<(Vec<Diagnostic>, Totals), LintError> {
        self.config.max_input_bytes.check(input.original_len())?;
        let normalized = input.normalized();
        let source = normalized.as_str();
        let mut units = UnitBudget::new(source, self.config.max_nodes)?;
        let context = LintContext::new(source)
            .with_parse_limits(self.config.parse_limits)
            .with_first_line(input.first_line());
        let active: Vec<&Rule> = self
            .registry
            .rules()
            .iter()
            .filter(|rule| self.config.is_rule_active(rule.info().id(), path))
            .collect();
        let needs = ScanNeeds::of_rules(active.iter().filter_map(|rule| match rule.info().id() {
            RuleId::BuiltIn(name) => Some(name),
            RuleId::Custom(_) => None,
        }));
        let wants_documents = active.iter().any(|rule| matches!(rule, Rule::Document(_)));
        // The loader builds every value before the collector can refuse the source, so a source
        // that might not fit is counted first
        if wants_documents && MaxLintNodes::units_upper(source.len()) > self.config.max_nodes.get()
        {
            let mut events = 0usize;
            Parser::validate_normalized_observed(
                normalized,
                &StreamBudget::new(self.config.parse_limits),
                lint_load_options(),
                |_| events = events.saturating_add(1),
            )?;
            units.check_events(events)?;
        }
        let mut collector = ScanCollector::new(normalized, source, context.source_context(), needs)
            .with_event_budget(units.remaining());
        let budget = StreamBudget::new(self.config.parse_limits);
        let docs = if wants_documents {
            Some(Parser::parse_normalized_observed(
                normalized,
                &budget,
                lint_load_options(),
                |item| collector.observe(item),
            )?)
        } else {
            Parser::validate_normalized_observed(
                normalized,
                &budget,
                lint_load_options(),
                |item| collector.observe(item),
            )?;
            None
        };
        units.charge_events(collector.events())?;
        let scan = collector.finish();
        units.charge_comments(scan.comments.len())?;
        let context = context.with_scan(scan);

        // The binding shortens the lifetime, so that the directives below can be borrowed
        let mut sink = sink;
        // Directive warnings sort after the rules at the same position
        sink.begin(&LintDirectiveRule, &self.config, usize::MAX);
        let report_directives =
            path.is_none_or(|path| !self.config.rules.is_ignored(RuleName::LintDirective, path));
        let directives =
            Directives::from_context(&context, &self.config, &self.registry, |finding| {
                if report_directives {
                    sink.push(finding);
                }
            });
        sink.set_directives(&directives);
        let rules = if directives.disables_file() {
            Vec::new()
        } else {
            active
        };

        // The rules that read the documents run first, so the documents (the bulk of the heap)
        // are freed before the other rules allocate; the sink orders by registry position.
        for (order, rule) in rules.iter().enumerate() {
            let Rule::Document(rule) = rule else {
                continue;
            };
            sink.begin(&**rule, &self.config, order);
            for (idx, value) in docs.iter().flatten().enumerate() {
                let first_line = context
                    .documents()
                    .get(idx)
                    .map_or(OneBased::FIRST, |d| d.first_line);
                let document = LintDocument { value, first_line };
                rule.check_into(&context, document, &self.config, &mut sink);
            }
        }
        drop(docs);

        for (order, rule) in rules.iter().enumerate() {
            if let Rule::Source(rule) = rule {
                sink.begin(&**rule, &self.config, order);
                rule.check_into(&context, &self.config, &mut sink);
            }
        }

        Ok(sink.finish())
    }

    /// Gets the current configuration.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_linter::{Linter, LintConfig};
    /// use fast_yaml_linter::config::RuleName;
    ///
    /// let config = LintConfig::new().with_disabled_rule(RuleName::Colons);
    /// let linter = Linter::with_config(config);
    ///
    /// assert!(!linter.config().rules.colons.enabled);
    /// ```
    #[must_use]
    pub const fn config(&self) -> &LintConfig {
        &self.config
    }

    /// Gets the rule registry.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_linter::Linter;
    ///
    /// let linter = Linter::default();
    /// assert!(!linter.registry().rules().is_empty());
    /// ```
    #[must_use]
    pub const fn registry(&self) -> &RuleRegistry {
        &self.registry
    }
}

impl Default for Linter {
    /// The built-in rules with the default configuration.
    fn default() -> Self {
        Self::with_config(LintConfig::default())
    }
}

/// Errors that can occur during linting.
#[derive(Debug, thiserror::Error)]
pub enum LintError {
    /// Failed to parse YAML.
    #[error(transparent)]
    ParseError(#[from] fast_yaml_core::ParseError),
    /// Source needs more lint units than [`LintConfig::max_nodes`].
    #[error("source needs more than {max} lint nodes (lines, parser events and comments)")]
    TooManyNodes {
        /// The budget the source exceeds.
        max: MaxLintNodes,
    },
    /// Source exceeds the configured input size limit.
    #[error(transparent)]
    InputTooLarge(#[from] InputTooLarge),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::test_support::config_with_rule;
    use crate::rules::{DocumentRule, LintRule, SourceRule};
    use std::assert_matches;
    use std::fmt::Write as _;

    fn indent(size: u64) -> IndentSize {
        IndentSize::try_from(size).unwrap()
    }

    struct AlwaysFlags(CustomRuleCode);

    impl AlwaysFlags {
        fn new() -> Self {
            Self(CustomRuleCode::new("always-flags").unwrap())
        }
    }

    impl LintRule for AlwaysFlags {
        fn id(&self) -> RuleId<'_> {
            RuleId::Custom(&self.0)
        }

        fn default_severity(&self) -> Severity {
            Severity::Hint
        }
    }

    impl SourceRule for AlwaysFlags {
        fn check_into(
            &self,
            context: &LintContext,
            _config: &LintConfig,
            sink: &mut DiagnosticSink<'_>,
        ) {
            let span = context
                .source_context()
                .span_at(context.source_context().line_start(OneBased::FIRST), 1);
            sink.push(crate::Finding::new("flagged", span));
        }
    }

    struct DocumentLines(CustomRuleCode);

    impl LintRule for DocumentLines {
        fn id(&self) -> RuleId<'_> {
            RuleId::Custom(&self.0)
        }

        fn default_severity(&self) -> Severity {
            Severity::Hint
        }
    }

    impl DocumentRule for DocumentLines {
        fn check_into(
            &self,
            context: &LintContext,
            document: LintDocument<'_>,
            _config: &LintConfig,
            sink: &mut DiagnosticSink<'_>,
        ) {
            let source_context = context.source_context();
            let span = source_context.span_at(source_context.line_start(document.first_line), 1);
            sink.push(crate::Finding::new(format!("{:?}", document.value), span));
        }
    }

    #[test]
    fn test_document_rule_sees_every_document_with_its_first_line() {
        let mut linter = Linter::with_config(LintConfig::new());
        let code = CustomRuleCode::new("document-lines").unwrap();
        linter
            .add_rule(Rule::Document(Box::new(DocumentLines(code))))
            .unwrap();
        let diagnostics = linter.lint("a: 1\n---\nb: 2\n---\nc: 3\n").unwrap();
        let found: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.code.as_str() == "document-lines")
            .map(|d| d.span.start.line().get())
            .collect();
        assert_eq!(found, [1, 3, 5]);
    }

    #[test]
    fn test_adding_a_rule_twice_is_an_error() {
        let mut linter = Linter::empty(LintConfig::default());
        linter
            .add_rule(Rule::Source(Box::new(AlwaysFlags::new())))
            .unwrap();
        assert!(
            linter
                .add_rule(Rule::Source(Box::new(AlwaysFlags::new())))
                .is_err()
        );
    }

    #[test]
    fn test_custom_rule_runs_with_default_severity() {
        let mut linter = Linter::with_config(LintConfig::new());
        linter
            .add_rule(Rule::Source(Box::new(AlwaysFlags::new())))
            .unwrap();
        let diagnostics = linter.lint("a: 1\n").unwrap();
        let flagged: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.code.as_str() == "always-flags")
            .collect();
        assert_eq!(flagged.len(), 1);
        assert_eq!(flagged[0].severity, Severity::Hint);
    }

    #[test]
    fn test_custom_rule_severity_override_and_disable() {
        let code = CustomRuleCode::new("always-flags").unwrap();
        let overridden = RuleSettings::<NoOptions> {
            severity: Some(Severity::Error),
            ..RuleSettings::default()
        };
        let mut linter =
            Linter::with_config(LintConfig::new().with_custom_rule(code.clone(), overridden));
        linter
            .add_rule(Rule::Source(Box::new(AlwaysFlags::new())))
            .unwrap();
        let diagnostics = linter.lint("a: 1\n").unwrap();
        let flagged = diagnostics
            .iter()
            .find(|d| d.code.as_str() == "always-flags")
            .unwrap();
        assert_eq!(flagged.severity, Severity::Error);

        let disabled = RuleSettings::<NoOptions> {
            enabled: false,
            ..RuleSettings::default()
        };
        let mut linter = Linter::with_config(LintConfig::new().with_custom_rule(code, disabled));
        linter
            .add_rule(Rule::Source(Box::new(AlwaysFlags::new())))
            .unwrap();
        let diagnostics = linter.lint("a: 1\n").unwrap();
        assert!(
            !diagnostics
                .iter()
                .any(|d| d.code.as_str() == "always-flags")
        );
    }

    #[test]
    fn test_builders_do_not_change_enablement() {
        let config = LintConfig::new()
            .with_disabled_rule(RuleName::LineLength)
            .with_max_line_length(NonZeroUsize::new(10));
        assert!(!config.rules.line_length.enabled);
        assert_eq!(config.rules.line_length.options.max, NonZeroUsize::new(10));
    }

    #[test]
    fn test_allow_duplicate_keys_can_be_reenabled_by_rules() {
        let mut config = LintConfig::new().with_disabled_rule(RuleName::DuplicateKey);
        config
            .rules
            .apply(serde_norway::Deserializer::from_str(
                "duplicate-key: {enabled: true}",
            ))
            .unwrap();
        let diagnostics = Linter::with_config(config).lint("k: 1\nk: 2\n").unwrap();
        assert!(
            diagnostics
                .iter()
                .any(|d| d.code.as_str() == "duplicate-key")
        );
    }

    #[test]
    fn test_issue_324_document_start_present_true_is_enforced() {
        let config = config_with_rule(RuleName::DocumentStart, "{present: true}");
        let diagnostics = Linter::with_config(config).lint("a: 1\n").unwrap();
        assert!(
            diagnostics
                .iter()
                .any(|d| d.code.as_str() == "document-start")
        );
    }

    #[test]
    fn test_lint_rejects_deeply_nested_input() {
        let input = format!("{}x", "- ".repeat(20_000));
        let err = Linter::default().lint(&input).unwrap_err();
        assert_matches!(
            err,
            LintError::ParseError(fast_yaml_core::ParseError::LimitExceeded { .. })
        );
    }

    fn run_on_2mib_stack(f: impl FnOnce() + Send + 'static) {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(f)
            .unwrap()
            .join()
            .unwrap();
    }

    fn lint_at_max_depth(input: &str) {
        let limits = ParseLimits {
            max_depth: fast_yaml_core::limits::MaxDepth::MAX,
            ..ParseLimits::default()
        };
        let linter = Linter::with_config(LintConfig::new().with_parse_limits(limits));
        assert!(linter.lint(input).is_ok());
    }

    #[test]
    fn test_lint_nested_maps_at_max_depth_on_2mib_stack() {
        run_on_2mib_stack(|| {
            let depth = fast_yaml_core::limits::MaxDepth::MAX.get();
            let mut input = String::new();
            for i in 0..depth {
                writeln!(input, "{}k:", " ".repeat(i)).unwrap();
            }
            input.push_str(&" ".repeat(depth));
            input.push('v');
            lint_at_max_depth(&input);
        });
    }

    #[test]
    fn test_lint_tagged_seq_at_max_depth_on_2mib_stack() {
        run_on_2mib_stack(|| {
            let depth = fast_yaml_core::limits::MaxDepth::MAX.get();
            let mut input = String::new();
            for i in 0..depth {
                writeln!(input, "{}- !t", "  ".repeat(i)).unwrap();
            }
            input.push_str(&"  ".repeat(depth));
            input.push('x');
            lint_at_max_depth(&input);
        });
    }

    #[test]
    fn test_lint_honors_parse_limits() {
        let limits = ParseLimits {
            max_depth: fast_yaml_core::limits::MaxDepth::new(2).unwrap(),
            ..ParseLimits::default()
        };
        let linter = Linter::with_config(LintConfig::new().with_parse_limits(limits));
        assert!(linter.lint("[[1]]").is_ok());
        assert_matches!(
            linter.lint("[[[1]]]"),
            Err(LintError::ParseError(
                fast_yaml_core::ParseError::LimitExceeded { .. }
            ))
        );
    }

    #[test]
    fn test_lint_honors_max_input_bytes() {
        let max = MaxInputBytes::new(5).unwrap();
        let linter = Linter::with_config(LintConfig::new().with_max_input_bytes(max));
        assert!(linter.lint("a: 1\n").is_ok());
        assert_matches!(
            linter.lint("a: 1\n#"),
            Err(LintError::InputTooLarge(InputTooLarge { size: 6, .. }))
        );
    }

    #[test]
    fn test_lint_honors_max_scan_ahead() {
        let limits = ParseLimits {
            max_scan_ahead: fast_yaml_core::limits::MaxScanAhead::new(8).unwrap(),
            ..ParseLimits::default()
        };
        let linter = Linter::with_config(LintConfig::new().with_parse_limits(limits));
        let source = "[1, 2, 3, 4, 5, 6, 7, 8, 9]";
        let scan_ahead = |result: Result<_, LintError>| {
            matches!(
                result,
                Err(LintError::ParseError(
                    fast_yaml_core::ParseError::LimitExceeded {
                        kind: fast_yaml_core::LimitKind::ScanAhead(_),
                        ..
                    }
                ))
            )
        };
        assert!(scan_ahead(linter.lint(source)));
        assert!(linter.lint("a: 1\n").is_ok());
    }

    #[test]
    fn test_max_input_bytes_counts_bom() {
        let max = MaxInputBytes::new(6).unwrap();
        let linter = Linter::with_config(LintConfig::new().with_max_input_bytes(max));
        assert!(linter.lint("a: 1\n").is_ok());
        assert_matches!(
            linter.lint("\u{feff}a: 1\n"),
            Err(LintError::InputTooLarge(InputTooLarge { size: 8, .. }))
        );
    }

    #[test]
    fn test_max_input_bytes_defaults() {
        assert_eq!(LintConfig::new().max_input_bytes, MaxInputBytes::DEFAULT);
    }

    #[test]
    fn test_lint_rejects_tag_prefix_amplification() {
        let mut input = format!("%TAG !e! tag:e.com,{}\n---\n", "a".repeat(100_000));
        input.extend((0..1_000).map(|i| format!("k{i}: !e!x v\n")));
        let err = Linter::default().lint(&input).unwrap_err();
        assert_matches!(
            err,
            LintError::ParseError(fast_yaml_core::ParseError::LimitExceeded {
                kind: fast_yaml_core::LimitKind::TagBytes(_),
                ..
            })
        );
    }

    #[test]
    fn test_config_default() {
        let config = LintConfig::default();
        assert_eq!(config.rules.line_length.options.max, NonZeroUsize::new(80));
        assert_eq!(config.rules.indentation.options.indent_size().get(), 2);
        assert_eq!(
            config.rules.document_start.options.present,
            MarkerPresence::Allowed
        );
        assert!(config.rules.duplicate_key.enabled);
    }

    #[test]
    fn test_config_builder() {
        let config = LintConfig::new()
            .with_max_line_length(NonZeroUsize::new(120))
            .with_indent_size(indent(4));

        assert_eq!(config.rules.line_length.options.max, NonZeroUsize::new(120));
        assert_eq!(config.rules.indentation.options.indent_size().get(), 4);
    }

    #[test]
    fn test_with_indent_size_replaces_spaces_from_a_rules_patch() {
        let mut config = LintConfig::new();
        config
            .rules
            .apply(serde_norway::Deserializer::from_str(
                "indentation: {spaces: 4}",
            ))
            .unwrap();
        assert_eq!(config.rules.indentation.options.indent_size().get(), 4);

        let config = config.with_indent_size(indent(2));
        assert_eq!(config.rules.indentation.options.indent_size().get(), 2);
    }

    #[test]
    fn test_matching_path_skips_the_file_system_without_ignore() {
        let missing = Path::new("no-such-dir/a.yaml");
        assert!(LintConfig::new().matching_path(missing).unwrap().is_none());

        let mut config = LintConfig::new();
        let base = std::env::temp_dir().canonicalize().unwrap();
        config
            .rules
            .apply_rule_at(
                RuleName::Colons,
                serde_norway::Deserializer::from_str("{ignore: 'gen/'}"),
                &base,
            )
            .unwrap();
        assert!(config.matching_path(missing).is_err());
        assert!(
            config
                .matching_path(&base.join("a.yaml"))
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn test_config_disabled_rules() {
        let config = LintConfig::new().with_disabled_rule(RuleName::LineLength);

        assert!(!config.is_rule_enabled(RuleId::BuiltIn(RuleName::LineLength)));
        assert!(config.is_rule_enabled(RuleId::BuiltIn(RuleName::DuplicateKey)));
    }

    #[test]
    fn test_linter_new() {
        let linter = Linter::empty(LintConfig::default());
        assert!(linter.registry().rules().is_empty());
    }

    #[test]
    fn test_linter_with_all_rules() {
        let linter = Linter::default();
        assert_eq!(
            linter.registry().rules().len(),
            25 + usize::from(cfg!(feature = "schema"))
        );
    }

    #[test]
    fn test_linter_with_config() {
        let config = LintConfig::new().with_indent_size(indent(4));
        let linter = Linter::with_config(config);
        assert_eq!(
            linter
                .config()
                .rules
                .indentation
                .options
                .indent_size()
                .get(),
            4
        );
        assert!(!linter.registry().rules().is_empty());
    }

    #[test]
    fn test_linter_with_config_detects_duplicate_keys() {
        let yaml = "key: 1\nkey: 2\n";
        let linter = Linter::with_config(LintConfig::new());
        let diagnostics = linter.lint(yaml).unwrap();
        assert!(
            diagnostics
                .iter()
                .any(|d| d.code.as_str() == "duplicate-key"),
            "Linter::with_config should detect duplicate keys"
        );
    }

    #[test]
    fn test_linter_lint_valid() {
        let yaml = "name: John\nage: 30";
        let linter = Linter::default();
        let diagnostics = linter.lint(yaml).unwrap();

        assert!(
            !diagnostics
                .iter()
                .any(|d| d.severity == crate::Severity::Error)
        );
    }

    #[test]
    fn test_linter_lint_invalid_yaml() {
        let yaml = "invalid: [unclosed";
        let linter = Linter::default();
        let result = linter.lint(yaml);

        assert!(result.is_err());
    }

    #[test]
    fn test_linter_disabled_rule() {
        let yaml = "very_long_line: this line is definitely longer than eighty characters and should trigger a warning";
        let config = LintConfig::new().with_disabled_rule(RuleName::LineLength);
        let linter = Linter::with_config(config);

        let diagnostics = linter.lint(yaml).unwrap();

        assert!(!diagnostics.iter().any(|d| d.code.as_str() == "line-length"));
    }

    #[test]
    fn test_multidoc_key_ordering_all_documents() {
        // Regression test for #142: key-ordering must fire in ALL documents, not just the first.
        let yaml = "---\nb: 1\na: 2\n---\nd: 1\nc: 2\n";
        let linter = Linter::with_config(LintConfig::new());
        let diagnostics = linter.lint(yaml).unwrap();

        let ordering_diags: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.code.as_str() == crate::config::RuleName::KeyOrdering.as_str())
            .collect();

        assert!(
            ordering_diags.len() >= 2,
            "key-ordering should fire in both documents, got {} diagnostics: {:?}",
            ordering_diags.len(),
            ordering_diags
        );
    }

    #[test]
    fn test_multidoc_empty_values_all_documents() {
        // Regression test for #142: empty-values must fire in ALL documents, not just the first.
        let yaml = "---\nfoo:\n---\nbar:\n";
        let linter = Linter::default();
        let diagnostics = linter.lint(yaml).unwrap();

        let empty_diags: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.code.as_str() == crate::config::RuleName::EmptyValues.as_str())
            .collect();

        assert_eq!(empty_diags.len(), 2, "{empty_diags:?}");
    }

    fn empty_value_lines(yaml: &str) -> Vec<usize> {
        Linter::default()
            .lint(yaml)
            .unwrap()
            .iter()
            .filter(|d| d.code.as_str() == crate::config::RuleName::EmptyValues.as_str())
            .map(|d| d.span.start.line().get())
            .collect()
    }

    #[test]
    fn test_multidoc_empty_values_reported_once_each() {
        assert_eq!(empty_value_lines("a:\n---\nb:\n...\n---\nc: yes\n"), [1, 3]);
        assert_eq!(empty_value_lines("a:\n---\nb:\n---\nc:\n"), [1, 3, 5]);
    }

    #[test]
    fn test_many_documents_empty_values_are_linear() {
        let yaml = "---\na:\n".repeat(3000);
        let start = std::time::Instant::now();
        assert_eq!(empty_value_lines(&yaml).len(), 3000);
        assert!(start.elapsed() < std::time::Duration::from_secs(10));
    }

    #[test]
    fn test_multidoc_truthy_positions_after_document_start() {
        let diags = Linter::default().lint("a: yes\n---\nb: no\n").unwrap();
        let lines: Vec<usize> = diags
            .iter()
            .filter(|d| d.code.as_str() == crate::config::RuleName::Truthy.as_str())
            .map(|d| d.span.start.line().get())
            .collect();
        assert_eq!(lines, [1, 3]);
    }

    #[test]
    fn test_single_doc_key_ordering_no_regression() {
        // Verify single-doc YAML with correct key order produces no key-ordering diagnostic.
        let yaml = "a: 1\nb: 2\nc: 3\n";
        let linter = Linter::default();
        let diagnostics = linter.lint(yaml).unwrap();

        assert!(
            !diagnostics
                .iter()
                .any(|d| d.code.as_str() == crate::config::RuleName::KeyOrdering.as_str()),
            "correctly ordered single-doc should produce no key-ordering diagnostics"
        );
    }

    #[test]
    fn test_single_doc_empty_values_no_regression() {
        // Verify single-doc YAML without empty values produces no empty-values diagnostic.
        let yaml = "foo: bar\nbaz: qux\n";
        let linter = Linter::default();
        let diagnostics = linter.lint(yaml).unwrap();

        assert!(
            !diagnostics
                .iter()
                .any(|d| d.code.as_str() == crate::config::RuleName::EmptyValues.as_str()),
            "single-doc without empty values should produce no empty-values diagnostics"
        );
    }

    #[test]
    fn test_require_document_start_missing() {
        let yaml = "key: value\n";
        let config = LintConfig::new().with_document_start(MarkerPresence::Required);
        let linter = Linter::with_config(config);
        let diagnostics = linter.lint(yaml).unwrap();
        assert!(
            diagnostics
                .iter()
                .any(|d| d.code.as_str() == crate::config::RuleName::DocumentStart.as_str()),
            "require_document_start=true must produce a diagnostic when '---' is absent"
        );
    }

    #[test]
    fn test_require_document_start_present() {
        let yaml = "---\nkey: value\n";
        let config = LintConfig::new().with_document_start(MarkerPresence::Required);
        let linter = Linter::with_config(config);
        let diagnostics = linter.lint(yaml).unwrap();
        assert!(
            !diagnostics
                .iter()
                .any(|d| d.code.as_str() == crate::config::RuleName::DocumentStart.as_str()),
            "require_document_start=true must not produce a diagnostic when '---' is present"
        );
    }

    #[test]
    fn test_require_document_end_missing() {
        let yaml = "key: value\n";
        let config = LintConfig::new().with_document_end(MarkerPresence::Required);
        let linter = Linter::with_config(config);
        let diagnostics = linter.lint(yaml).unwrap();
        assert!(
            diagnostics
                .iter()
                .any(|d| d.code.as_str() == crate::config::RuleName::DocumentEnd.as_str()),
            "require_document_end=true must produce a diagnostic when '...' is absent"
        );
    }

    #[test]
    fn test_require_document_end_present() {
        let yaml = "key: value\n...\n";
        let config = LintConfig::new().with_document_end(MarkerPresence::Required);
        let linter = Linter::with_config(config);
        let diagnostics = linter.lint(yaml).unwrap();
        assert!(
            !diagnostics
                .iter()
                .any(|d| d.code.as_str() == crate::config::RuleName::DocumentEnd.as_str()),
            "require_document_end=true must not produce a diagnostic when '...' is present"
        );
    }

    #[test]
    fn test_document_start_forbidden_flags_existing_marker() {
        let yaml = "---\nkey: value\n";
        let config = config_with_rule(RuleName::DocumentStart, "{present: forbidden}");
        let linter = Linter::with_config(config);
        let diagnostics = linter.lint(yaml).unwrap();
        assert!(
            diagnostics
                .iter()
                .any(|d| d.code.as_str() == crate::config::RuleName::DocumentStart.as_str()),
            "present=forbidden must flag an existing '---'"
        );
    }

    #[test]
    fn test_linter_rule_config_disabled_suppresses_rule() {
        // Regression test for #133: a rule disabled through configuration must not run.
        let yaml = "very_long_line: this line is definitely longer than eighty characters and should trigger a warning";
        let config = config_with_rule(RuleName::LineLength, "disable");
        let linter = Linter::with_config(config);

        let diagnostics = linter.lint(yaml).unwrap();

        assert!(
            !diagnostics.iter().any(|d| d.code.as_str() == "line-length"),
            "a disabled rule should not produce diagnostics"
        );
    }

    fn assert_same_coordinates(plain: &[Diagnostic], bom: &[Diagnostic], normalized: &str) {
        assert_ne!(plain, []);
        assert_eq!(plain.len(), bom.len());
        for (p, b) in plain.iter().zip(bom) {
            assert_eq!(p.code, b.code);
            assert_eq!(p.span, b.span, "{}", p.code.as_str());
            assert_eq!(
                p.suggestions.iter().map(|s| s.span).collect::<Vec<_>>(),
                b.suggestions.iter().map(|s| s.span).collect::<Vec<_>>(),
                "{}",
                p.code.as_str()
            );
            assert!(
                normalized
                    .get(b.span.start.offset()..b.span.end.offset())
                    .is_some()
            );
        }
    }

    #[test]
    fn test_lint_bom_input_uses_normalized_coordinates() {
        let linter = Linter::default();
        let plain = linter.lint("# c\na: 1").unwrap();
        let bom = linter.lint("\u{FEFF}# c\na: 1").unwrap();
        assert_same_coordinates(&plain, &bom, "# c\na: 1");
    }

    #[test]
    fn test_lint_prefix_bom_lines_use_normalized_coordinates() {
        let linter = Linter::default();
        let bom = '\u{FEFF}';
        for (plain_src, bom_src) in [
            (
                "a: 1\n...\nb: 2   \nc:  3\n".to_owned(),
                format!("a: 1\n...\n{bom}b: 2   \nc:  3\n"),
            ),
            (
                "a: 1\n...\n# c\n---\nb: 2   \n".to_owned(),
                format!("{bom}a: 1\n...\n{bom}# c\n{bom}---\nb: 2   \n"),
            ),
        ] {
            let plain = linter.lint(&plain_src).unwrap();
            let shifted = linter.lint(&bom_src).unwrap();
            assert_same_coordinates(&plain, &shifted, &plain_src);
        }
    }

    #[test]
    fn test_lint_rejects_non_printable_characters() {
        let linter = Linter::default();
        for source in ["a: \u{FFFE}", "a: 1\u{7F}", "a: \"x\u{86}\""] {
            assert!(linter.lint(source).is_err(), "{source:?}");
        }
    }

    #[test]
    fn test_lint_rejects_nul() {
        assert!(Linter::default().lint("a: 1\0\nb: 2").is_err());
    }

    #[test]
    fn test_lint_bom_uses_normalized_coordinates() {
        let linter = Linter::default();
        let src = "a: 1";
        let plain = linter.lint(src).unwrap();
        let bom = linter.lint("\u{FEFF}a: 1").unwrap();
        assert_same_coordinates(&plain, &bom, src);
    }

    #[test]
    fn test_lint_bom_before_mapping_no_error() {
        let diagnostics = Linter::default().lint("\u{FEFF}a: 1\n").unwrap();
        assert!(diagnostics.is_empty(), "unexpected: {diagnostics:?}");
    }

    #[test]
    fn lint_reports_merge_error_hidden_by_duplicate_key() {
        let err = Linter::default().lint("x: {<<: 1}\nx: 2\n").unwrap_err();
        assert!(err.to_string().contains("line 1, column 5"), "{err}");
    }

    #[test]
    fn test_comment_only_source_lints_without_documents() {
        let diagnostics = Linter::default().lint("# only a comment\n").unwrap();
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn test_lint_scans_comments_in_the_loader_pass() {
        let diagnostics = Linter::default().lint("a: 1\n---\nb: 2 #x\n").unwrap();
        let lines: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.code.as_str() == "comments")
            .map(|d| d.span.start.line().get())
            .collect();
        assert_eq!(lines, [3, 3]);
    }

    #[test]
    fn test_lint_applies_directives_under_the_configured_limits() {
        use fast_yaml_core::limits::{MaxDepth, ParseLimits};
        use std::fmt::Write as _;

        let mut source = String::from("# fy: disable-file\n");
        for depth in 0..300 {
            writeln!(source, "{}k:", " ".repeat(depth)).unwrap();
        }
        writeln!(source, "{}v: 1 ", " ".repeat(300)).unwrap();

        let limits = |depth| ParseLimits {
            max_depth: MaxDepth::new(depth).unwrap(),
            ..ParseLimits::default()
        };
        let raised = Linter::with_config(LintConfig::new().with_parse_limits(limits(512)));
        assert_eq!(raised.lint(&source).unwrap(), []);

        let lowered = Linter::with_config(LintConfig::new().with_parse_limits(limits(8)));
        assert_matches!(lowered.lint(&source), Err(LintError::ParseError(_)));
    }

    fn budgeted(max: usize, source: &str) -> Result<Vec<Diagnostic>, LintError> {
        let max = MaxLintNodes::new(NonZeroUsize::new(max).unwrap());
        Linter::with_config(LintConfig::new().with_max_nodes(max)).lint(source)
    }

    /// The smallest budget `source` lints under.
    fn units_of(source: &str) -> usize {
        (1..=MaxLintNodes::units_upper(source.len()))
            .find(|&max| budgeted(max, source).is_ok())
            .unwrap()
    }

    #[test]
    fn test_units_are_lines_events_and_two_per_comment() {
        // stream start and end, document start and end, mapping start and end, key, value
        assert_eq!(units_of("k: 1\n"), 1 + 8);
        assert_eq!(units_of("k: 1\n# a\n"), 2 + 8 + 2);
        assert_eq!(units_of("k: 1\r\n\r\n\r"), 3 + 8);
    }

    #[test]
    fn test_units_upper_bounds_the_densest_sources() {
        let dense = format!("[{}]", ":,".repeat(200));
        let nested = "- ".repeat(100) + "a\n";
        let explicit = "?\n".repeat(100);
        let comments = "#\n".repeat(100);
        let breaks = "\n".repeat(100);
        for source in [&dense, &nested, &explicit, &comments, &breaks, "#", "", "a"] {
            assert!(
                budgeted(MaxLintNodes::units_upper(source.len()), source).is_ok(),
                "{source:?}"
            );
        }
    }

    #[test]
    fn test_over_budget_is_refused_with_and_without_document_rules() {
        let source = "- 1\n".repeat(100);
        for linter in [Linter::default(), Linter::empty(LintConfig::default())] {
            let max = MaxLintNodes::new(NonZeroUsize::new(150).unwrap());
            let config = linter.config().clone().with_max_nodes(max);
            let linter = if linter.registry().rules().is_empty() {
                Linter::empty(config)
            } else {
                Linter::with_config(config)
            };
            assert_matches!(
                linter.lint(&source),
                Err(LintError::TooManyNodes { max: refused }) if refused == max
            );
        }
    }
}
