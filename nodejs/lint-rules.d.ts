/* hand-written; napi injects it into index.d.ts (package.json napi.dtsHeaderFile) */
/* eslint-disable */
/** Every upper- and lower-case spelling of `S`, for names the linter matches ignoring case. */
export type AnyCase<S extends string> = S extends `${infer Head}${infer Tail}`
  ? `${Uppercase<Head> | Lowercase<Head>}${AnyCase<Tail>}`
  : S

/** Diagnostic severity as accepted in rule configuration (case-insensitive). */
export type RuleSeverity = AnyCase<'error' | 'warning' | 'info' | 'hint'>

/** Keys common to every rule entry. */
export interface RuleEntryBase {
  /** Whether the rule runs (default: true). */
  enabled?: boolean
  /** Severity override for the rule. */
  severity?: RuleSeverity
  /** yamllint spelling of `severity`; cannot be combined with it. */
  level?: RuleSeverity
  /** Gitignore-style patterns of files the rule skips, relative to the working directory. */
  ignore?: string | string[]
  /** Files with one ignore pattern per line, relative to the working directory; excludes `ignore`. */
  'ignore-from-file'?: string | string[]
}

/** Spacing options shared by `braces` and `brackets`. */
export interface FlowRuleOptions {
  forbid?: boolean | 'no' | 'non-empty' | 'all'
  'min-spaces-inside'?: number
  'max-spaces-inside'?: number
  'min-spaces-inside-empty'?: number
  'max-spaces-inside-empty'?: number
}

/** Options of each built-in rule, keyed by rule code. */
export interface RuleOptionsByRule {
  braces: FlowRuleOptions
  brackets: FlowRuleOptions
  colons: { 'max-spaces-before'?: number; 'max-spaces-after'?: number }
  commas: { 'max-spaces-before'?: number; 'min-spaces-after'?: number; 'max-spaces-after'?: number }
  hyphens: { 'max-spaces-after'?: number }
  comments: {
    'require-starting-space'?: boolean
    'ignore-shebangs'?: boolean
    'min-spaces-from-content'?: number
  }
  'comments-indentation': {}
  'document-start': { present?: boolean | 'required' | 'forbidden' | 'allowed' }
  'document-end': { present?: boolean | 'required' | 'forbidden' | 'allowed' }
  'empty-lines': { max?: number; 'max-start'?: number; 'max-end'?: number }
  'empty-values': {
    'forbid-in-block-mappings'?: boolean
    'forbid-in-flow-mappings'?: boolean
    'forbid-in-block-sequences'?: boolean
  }
  'float-values': {
    'require-numeral-before-decimal'?: boolean
    'forbid-scientific-notation'?: boolean
    'forbid-nan'?: boolean
    'forbid-inf'?: boolean
  }
  indentation: {
    'indent-size'?: number
    spaces?: number | 'consistent'
    'indent-sequences'?: boolean | 'whatever' | 'consistent'
    'check-multi-line-strings'?: boolean
  }
  'key-ordering': { 'case-sensitive'?: boolean; 'ignored-keys'?: string[] }
  'line-length': {
    max?: number | null
    'allow-non-breakable-words'?: boolean
    'allow-non-breakable-inline-mappings'?: boolean
  }
  'new-lines': { type?: 'unix' | 'dos' | 'platform' }
  'new-line-at-end-of-file': {}
  'set-values': {}
  'octal-values': { 'forbid-implicit-octal'?: boolean; 'forbid-explicit-octal'?: boolean }
  'quoted-strings': {
    'quote-type'?: 'any' | 'single' | 'double' | 'consistent'
    required?: boolean | 'always' | 'not-required' | 'only-when-needed' | 'never'
    'extra-required'?: string[]
    'extra-allowed'?: string[]
    'allow-quoted-quotes'?: boolean
    'check-keys'?: boolean
  }
  'trailing-whitespace': {}
  truthy: { 'allowed-values'?: string[]; 'check-keys'?: boolean }
  'lint-directive': {}
  'duplicate-key': { 'forbid-duplicated-merge-keys'?: boolean }
  'invalid-anchor': {
    'forbid-undeclared-aliases'?: true
    'forbid-duplicated-anchors'?: boolean
    'forbid-unused-anchors'?: boolean
  }
}

/** Code of a built-in lint rule. */
export type LintRuleName = keyof RuleOptionsByRule

/** Code of a diagnostic: a rule, or the summary of diagnostics left out by `maxDiagnostics`. */
export type LintDiagnosticCode = LintRuleName | 'diagnostic-limit'

/** One rule entry: a severity, `'enable'`, `'disable'` or an object with options. */
export type RuleEntry<R extends LintRuleName> =
  | RuleSeverity
  | AnyCase<'enable' | 'disable'>
  | null
  | (RuleEntryBase & RuleOptionsByRule[R])

/** Per-rule configuration patch; the same shape as `rules:` in the `fy lint --config` file. */
export type LintRulesConfig = { [R in LintRuleName]?: RuleEntry<R> } & {
  /** yamllint's name for `duplicate-key`. */
  'key-duplicates'?: RuleEntry<'duplicate-key'>
  /** yamllint's name for `trailing-whitespace`. */
  'trailing-spaces'?: RuleEntry<'trailing-whitespace'>
  /** yamllint's name for `invalid-anchor`. */
  anchors?: RuleEntry<'invalid-anchor'>
}
