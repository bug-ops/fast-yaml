/**
 * Acceptance tests: declared lint option values and diagnostic codes match the runtime
 * (#827, #801).
 */

import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { lint } from '../index';

const require = createRequire(import.meta.url);
const root = join(__dirname, '..');
const read = (path: string): string =>
  readFileSync(join(root, path), 'utf8').replaceAll('\r\n', '\n');

const options = (() => {
  const source = read('lint-rules.d.ts');
  const table = source.slice(source.indexOf('export interface RuleOptionsByRule'));
  return table.slice(0, table.indexOf('\n}'));
})();

interface Declared {
  rule: string;
  option: string;
  literals: string[];
}

/** Every option of `RuleOptionsByRule` whose declared type has string literals. */
function declared(): Declared[] {
  const found: Declared[] = [];
  const flow =
    read('lint-rules.d.ts').match(/interface FlowRuleOptions \{([\s\S]*?)\n\}/)?.[1] ?? '';
  const blocks = [
    ...['braces', 'brackets'].map((rule) => [rule, flow] as const),
    ...[...options.matchAll(/^ {2}'?([a-z-]+)'?: \{([\s\S]*?)\}$/gm)].map(
      (m) => [m[1], m[2]] as const
    ),
  ];
  for (const [rule, body] of blocks) {
    for (const match of body.matchAll(/'?([a-z-]+)'?\?: ([^\n;}]+)/g)) {
      const literals = [...match[2].matchAll(/'([a-z-]+)'/g)].map((m) => m[1]);
      if (literals.length > 0) found.push({ rule, option: match[1], literals });
    }
  }
  return found;
}

function rejection(rule: string, option: string, value: unknown): string | undefined {
  try {
    lint('a: 1\n', { rules: { [rule]: { [option]: value } } });
    return undefined;
  } catch (error) {
    return (error as Error).message;
  }
}

describe('option value domains', () => {
  // Passes before the change: guards against drift from now on.
  it('accepts every declared literal', () => {
    const all = declared();
    expect(all.map((d) => d.option)).toContain('quote-type');
    const rejected = all.flatMap(({ rule, option, literals }) =>
      literals
        .filter((value) => rejection(rule, option, value))
        .map((v) => `${rule}.${option}=${v}`)
    );
    expect(rejected).toEqual([]);
  });

  // Passes before the change: guards against drift from now on.
  it('declares every literal the runtime lists when it rejects a value', () => {
    const missing = declared().flatMap(({ rule, option, literals }) => {
      const message = rejection(rule, option, 'no-such-value') ?? '';
      const listed = [...message.matchAll(/`([a-z-]+)`/g)].map((m) => m[1]);
      return listed
        .filter((value) => value !== option && value !== 'no-such-value')
        .filter((value) => !literals.includes(value))
        .map((value) => `${rule}.${option}=${value}`);
    });
    expect(missing).toEqual([]);
  });
});

describe('Diagnostic.code', () => {
  it('is declared as the diagnostic code union', () => {
    const declarations = read('index.d.ts');
    const diagnostic = declarations.slice(declarations.indexOf('export interface Diagnostic {'));
    expect(diagnostic.slice(0, diagnostic.indexOf('\n}'))).toMatch(/\bcode: LintDiagnosticCode\b/);
  });

  it('includes every rule name and no arbitrary string', () => {
    const tsc = join(require.resolve('typescript/package.json'), '..', 'bin', 'tsc');
    let output = '';
    try {
      execFileSync(
        process.execPath,
        [
          tsc,
          '--ignoreConfig',
          '--noEmit',
          '--strict',
          '--skipLibCheck',
          '--target',
          'es2022',
          '--module',
          'esnext',
          '--moduleResolution',
          'bundler',
          '--types',
          'node',
          '__test__/accept-827-codes.types.ts',
        ],
        { cwd: root, encoding: 'utf8' }
      );
    } catch (error) {
      output = String((error as { stdout?: string }).stdout);
    }
    expect(output).toBe('');
  });
});

describe('tool configuration (#801)', () => {
  it('matches the installed Biome and has no deprecated field', () => {
    const biome = JSON.parse(read('biome.json')) as {
      $schema: string;
      linter: { rules: Record<string, unknown> };
    };
    const installed = require('@biomejs/biome/package.json') as { version: string };
    expect(biome.$schema).toContain(`/schemas/${installed.version}/`);
    expect(biome.linter.rules).not.toHaveProperty('recommended');
  });

  it('keeps the Vite config in an ES module', () => {
    expect(existsSync(join(root, 'vitest.config.mts'))).toBe(true);
    expect(existsSync(join(root, 'vitest.config.ts'))).toBe(false);
  });
});
