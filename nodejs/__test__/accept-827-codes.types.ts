import type { Diagnostic, LintDiagnosticCode, LintRuleName } from '../index';

export const fromRule = (name: LintRuleName): Diagnostic['code'] => name;
export const same = (code: Diagnostic['code']): LintDiagnosticCode => code;

// @ts-expect-error an arbitrary string is not a diagnostic code
export const arbitrary: Diagnostic['code'] = 'no-such-rule';
