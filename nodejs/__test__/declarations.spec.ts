/**
 * Checks of the published declarations and loader: what a consumer can type-check
 * must match what the package ships and accepts at run time.
 */

import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { lint } from '../index';

const require = createRequire(import.meta.url);
const root = join(__dirname, '..');
// Windows checkouts may use CRLF, which the patterns below do not expect.
const read = (path: string): string =>
  readFileSync(join(root, path), 'utf8').replaceAll('\r\n', '\n');

function typeCheck(files: string[]): string {
  const tsc = join(require.resolve('typescript/package.json'), '..', 'bin', 'tsc');
  const flags = [
    '--ignoreConfig',
    '--noEmit',
    '--strict',
    '--isolatedModules',
    '--skipLibCheck',
    '--target',
    'es2022',
    '--module',
    'esnext',
    '--moduleResolution',
    'bundler',
    '--types',
    'node',
  ];
  try {
    execFileSync(process.execPath, [tsc, ...flags, ...files], { cwd: root, encoding: 'utf8' });
    return '';
  } catch (error) {
    return String((error as { stdout?: string }).stdout ?? error);
  }
}

/** Rule codes of the linter's registry, read from the macro that defines it. */
function registry(): string[] {
  const source = read('../crates/fast-yaml-linter/src/config/rules.rs');
  const table = source.slice(source.indexOf('\nbuiltin_rules! {'));
  return [...table.slice(0, table.indexOf('\n}')).matchAll(/\(\w+, \w+, "([a-z-]+)"/g)].map(
    (match) => match[1]
  );
}

/** Option keys of `rule`, as the runtime names them when it rejects an unknown one. */
function optionKeys(rule: string): string[] {
  try {
    lint('a: 1', { rules: { [rule]: { 'no-such-option': 1 } } });
  } catch (error) {
    const message = (error as Error).message.split(' (also accepted')[0];
    if (message.includes('there are no fields')) return [];
    const expected = message.slice(message.indexOf(', expected'));
    return [...expected.matchAll(/`([a-z-]+)`/g)].map((match) => match[1]);
  }
  throw new Error(`rule ${rule} accepted an unknown option`);
}

const record = (keys: string[]): string =>
  `{ ${keys.map((key) => `${JSON.stringify(key)}: true`).join(', ')} }`;

let scratch = '';

beforeAll(() => {
  scratch = mkdtempSync(join(tmpdir(), 'fastyaml-dts-'));
  writeFileSync(join(scratch, 'package.json'), '{"type":"module"}');
});

afterAll(() => {
  rmSync(scratch, { recursive: true, force: true });
});

const declarations = JSON.stringify(join(root, 'index'));

describe('published declarations', () => {
  it('type-check for a consumer with isolatedModules', () => {
    expect(typeCheck(['__test__/consumer.types.ts'])).toBe('');
  });

  it('list exactly the registry rules and their options', () => {
    const rules = registry();
    expect(rules).toContain('lint-directive');
    const lines = rules.map(
      (rule, index) =>
        `export const options${index}: Record<keyof RuleOptionsByRule['${rule}'], true> = ${record(optionKeys(rule))};`
    );
    const file = join(scratch, 'registry.ts');
    writeFileSync(
      file,
      [
        `import type { LintRuleName, RuleOptionsByRule } from ${declarations};`,
        `export const rules: Record<LintRuleName, true> = ${record(rules)};`,
        ...lines,
      ].join('\n')
    );
    expect(typeCheck([file])).toBe('');
  });

  it('cover the diagnostic-limit summary code', () => {
    const found = lint('a: yes\nb: yes\nc: yes\n', { maxDiagnostics: 1 });
    expect(found.map((d) => d.code)).toContain('diagnostic-limit');
  });

  it('declare no test-only exports', () => {
    expect(read('index.d.ts')).not.toMatch(/testPanic/);
    expect(read('index.js')).not.toMatch(/testPanic/);
  });

  it('compile the README imports and declarations', () => {
    const blocks = [...read('README.md').matchAll(/```typescript\n([\s\S]*?)```/g)];
    const files = blocks
      .map((match) => match[1])
      .filter((block) => block.includes("from 'fastyaml-rs'"))
      .map((block, index) => {
        const file = join(scratch, `readme${index}.ts`);
        writeFileSync(file, `${block.replaceAll("'fastyaml-rs'", declarations)}\nexport {};\n`);
        return file;
      });
    expect(files.length).toBeGreaterThan(0);
    // Snippets use placeholder variables, so only missing exports and redeclarations fail.
    const errors = typeCheck(files)
      .split('\n')
      .filter((line) => /error TS(2305|2724|2451)/.test(line));
    expect(errors).toEqual([]);
  });
});

describe('option value domains', () => {
  /** `[rule, option, declared string literals]` of every option in `RuleOptionsByRule`. */
  function declaredOptions(): [string, string, string[]][] {
    const source = read('lint-rules.d.ts');
    const block = (start: string): string => {
      const rest = source.slice(source.indexOf(start));
      return rest.slice(0, rest.indexOf('\n}'));
    };
    const flow = block('interface FlowRuleOptions');
    const table = block('interface RuleOptionsByRule');
    const bodies = [
      ['braces', flow],
      ['brackets', flow],
      ...[...table.matchAll(/^ {2}'?([a-z-]+)'?: \{([\s\S]*?)\}$/gm)].map((m) => [m[1], m[2]]),
    ];
    return bodies.flatMap(([rule, body]) =>
      [...body.matchAll(/'?([a-z-]+)'?\?: ([^\n;}]+)/g)].map((m): [string, string, string[]] => [
        rule,
        m[1],
        [...m[2].matchAll(/'([a-z-]+)'/g)].map((literal) => literal[1]).toSorted(),
      ])
    );
  }

  /** The string values the runtime lists when it rejects one, quoted either way. */
  function listedValues(rule: string, option: string): string[] {
    try {
      lint('a: 1\n', { rules: { [rule]: { [option]: 'no-such-value' } } });
    } catch (error) {
      const message = (error as Error).message;
      const expected = message.slice(message.indexOf('expected'));
      return [...expected.matchAll(/[`']([a-z-]+)[`']/g)].map((m) => m[1]).toSorted();
    }
    return [];
  }

  it('declares exactly the string values the runtime lists', () => {
    const options = declaredOptions();
    expect(options.map(([, option]) => option)).toContain('forbid');
    const declared = options.map(([rule, option, values]) => [`${rule}.${option}`, values]);
    const listed = options.map(([rule, option]) => [
      `${rule}.${option}`,
      listedValues(rule, option),
    ]);
    expect(listed).toEqual(declared);
  });
});

describe('loader', () => {
  it('names every shipped binary as supported', () => {
    const shipped = (JSON.parse(read('package.json')) as { files: string[] }).files
      .flatMap((file) => /^fastyaml-rs\.(.+)\.node$/.exec(file)?.[1] ?? [])
      .toSorted();
    const listed = read('main.js').match(/const supported = \[([\s\S]*?)\];/)?.[1] ?? '';
    expect([...listed.matchAll(/'([^']+)'/g)].map((m) => m[1]).toSorted()).toEqual(shipped);
  });

  it('resolves native bindings from local files only', () => {
    const specifiers = [...read('index.js').matchAll(/require\('(fastyaml-rs[^']*)'\)/g)];
    expect(specifiers).toEqual([]);
    expect(read('index.js')).toMatch(/require\('\.\/fastyaml-rs\./);
  });
});
