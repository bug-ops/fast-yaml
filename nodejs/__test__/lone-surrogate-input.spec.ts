/**
 * Every entry point that reads a string refuses a lone surrogate instead of replacing it with
 * U+FFFD (#920).
 */

import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import {
  formatFiles,
  formatFilesInPlace,
  Linter,
  lint,
  load,
  loadAll,
  Mark,
  parseParallel,
  parseParallelAsync,
  processFiles,
  safeLoad,
  safeLoadAll,
} from '..';

const lone = (name: string, unit: string, position: number) =>
  `${name} holds a lone surrogate U+${unit} at position ${position}`;

const parsers: [string, (text: string) => unknown][] = [
  ['safeLoad', (text) => safeLoad(text)],
  ['safeLoadAll', (text) => safeLoadAll(text)],
  ['load', (text) => load(text)],
  ['loadAll', (text) => loadAll(text)],
  ['parseParallel', (text) => parseParallel(text)],
];

const linters: [string, (source: string, path?: string) => unknown][] = [
  ['lint', (source, path) => lint(source, null, path)],
  ['Linter.lint', (source, path) => Linter.withAllRules().lint(source, path)],
];

describe.each(parsers)('%s input (#920)', (_name, parse) => {
  it.each([
    ['in a value', 'a: \ud800', 'D800', 3],
    ['in a key', '\udc00: 1', 'DC00', 0],
    ['after a pair and U+FFFD', 'a: \u{1f600}\ufffd\udbff', 'DBFF', 6],
  ])('refuses a lone surrogate %s', (_case, text, unit, position) => {
    expect(() => parse(text)).toThrow(
      expect.objectContaining({ code: 'InvalidArg', message: lone('yamlStr', unit, position) })
    );
  });

  it('keeps U+FFFD and surrogate pairs', () => {
    expect([parse('a: \u{1f600}\ufffd')].flat()).toEqual([{ a: '\u{1f600}\ufffd' }]);
  });
});

describe('parseParallelAsync input (#920)', () => {
  it('rejects the promise', async () => {
    await expect(parseParallelAsync('a: \ud800')).rejects.toMatchObject({
      code: 'InvalidArg',
      message: lone('yamlStr', 'D800', 3),
    });
  });

  it('keeps U+FFFD', async () => {
    await expect(parseParallelAsync('a: \ufffd')).resolves.toEqual([{ a: '\ufffd' }]);
  });
});

describe.each(linters)('%s input (#920)', (_name, run) => {
  it('refuses a lone surrogate in the source', () => {
    expect(() => run('a: \ud800\n')).toThrow(lone('source', 'D800', 3));
  });

  it('refuses a lone surrogate in the path', () => {
    expect(() => run('a: 1\n', 'a\udfff.yaml')).toThrow(lone('path', 'DFFF', 1));
  });

  it('keeps U+FFFD', () => {
    expect(() => run('a: \ufffd\n', '\ufffd.yaml')).not.toThrow();
  });
});

describe('lint configuration strings (#920)', () => {
  it.each([
    ['a disabled rule', { disabledRules: ['key-ordering', 'x\ud800'] }, 'disabledRules[1]', 1],
    ['a rule name', { rules: { 'x\ud800': 'warning' } }, 'a string in rules', 1],
    ['a severity', { rules: { 'key-ordering': '\ud800' } }, 'a string in rules', 0],
    [
      'a list item',
      { rules: { 'quoted-strings': { 'extra-required': ['ok', 'a\ud800'] } } },
      'a string in rules',
      1,
    ],
  ])('refuses a lone surrogate in %s', (_case, config, name, position) => {
    expect(() => new Linter(config as never)).toThrow(lone(name, 'D800', position));
    expect(() => lint('a: 1\n', config as never)).toThrow(lone(name, 'D800', position));
  });
});

describe('Mark name (#920)', () => {
  it('refuses a lone surrogate', () => {
    expect(() => new Mark('in\ud800', 0, 0)).toThrow(lone('name', 'D800', 2));
  });

  it('keeps U+FFFD', () => {
    expect(new Mark('\ufffd', 0, 0).name).toBe('\ufffd');
  });
});

describe('file paths (#920)', () => {
  const source = 'key:    value\n';
  let dir: string;
  let replaced: string;
  let bad: string;

  beforeEach(() => {
    dir = mkdtempSync(join(tmpdir(), 'surrogate-'));
    // The file Node-API's replacement of `bad` would name.
    replaced = join(dir, 'a\ufffd.yaml');
    bad = join(dir, 'a\ud800.yaml');
    writeFileSync(replaced, source);
  });

  afterEach(() => rmSync(dir, { recursive: true, force: true }));

  it('formatFilesInPlace does not rewrite the U+FFFD-named file', () => {
    expect(() => formatFilesInPlace([bad])).toThrow(
      lone('paths[0]', 'D800', bad.indexOf('\ud800'))
    );
    expect(readFileSync(replaced, 'utf8')).toBe(source);
  });

  it.each([
    ['processFiles', (paths: string[]) => processFiles(paths)],
    ['formatFiles', (paths: string[]) => formatFiles(paths)],
    ['formatFilesInPlace', (paths: string[]) => formatFilesInPlace(paths)],
  ])('%s refuses the whole call before touching a file', (_name, run) => {
    expect(() => run([replaced, bad])).toThrow(
      expect.objectContaining({
        code: 'InvalidArg',
        message: lone('paths[1]', 'D800', bad.indexOf('\ud800')),
      })
    );
    expect(readFileSync(replaced, 'utf8')).toBe(source);
  });

  it('formatFilesInPlace refuses a lone surrogate in baseDir', () => {
    const baseDir = `${dir}\udc00`;
    expect(() => formatFilesInPlace([replaced], null, { baseDir })).toThrow(
      lone('baseDir', 'DC00', dir.length)
    );
    expect(readFileSync(replaced, 'utf8')).toBe(source);
  });

  it('formats a file whose name holds U+FFFD', () => {
    expect(formatFilesInPlace([replaced]).changed).toBe(1);
    expect(readFileSync(replaced, 'utf8')).toBe('key: value\n');
  });
});
