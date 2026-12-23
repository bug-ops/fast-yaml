/**
 * Acceptance tests: `LoadOptions.filename` names the input in load errors (#940).
 */

import { describe, expect, it } from 'vitest';
import { load, loadAll, safeLoad, safeLoadAll } from '../index';

const loaders = [
  ['safeLoad', safeLoad],
  ['safeLoadAll', safeLoadAll],
  ['load', load],
  ['loadAll', loadAll],
] as const;

function messageOf(run: () => unknown): string {
  try {
    run();
  } catch (error) {
    return (error as Error).message;
  }
  throw new Error('nothing was thrown');
}

const filename = 'zz.yaml';

describe.each(loaders)('%s with filename (#940)', (_name, loader) => {
  it('names the file before a syntax error', () => {
    const plain = messageOf(() => loader('a: ['));
    expect(messageOf(() => loader('a: [', { filename }))).toBe(`${filename}: ${plain}`);
  });

  // Guard: passes before the change
  it('leaves the message as it is for an empty filename', () => {
    const plain = messageOf(() => loader('a: ['));
    expect(messageOf(() => loader('a: [', { filename: '' }))).toBe(plain);
  });
});

describe('document errors that are not syntax errors (#940)', () => {
  it('names the file when the input is over the size limit', () => {
    const large = 'x: '.repeat(35_000_000);
    expect(() => safeLoad(large, { filename })).toThrow(/^zz\.yaml: .*exceeds maximum/);
  }, 60_000);

  it('names the file for a key collision', () => {
    const clash = '1.0: a\n"1": b\n';
    const plain = messageOf(() => safeLoad(clash));
    expect(messageOf(() => safeLoad(clash, { filename }))).toBe(`${filename}: ${plain}`);
  });
});

// Guard: passes before the change
describe('errors about the arguments are not prefixed (#940)', () => {
  it.each([
    ['an option out of range', () => safeLoad('a: 1', { filename, maxDepth: -1 })],
    ['input that is no string', () => safeLoad(1 as unknown as string, { filename })],
    ['a lone surrogate', () => safeLoad('a: \uD800', { filename })],
  ])('%s', (_what, run) => {
    expect(messageOf(run)).not.toContain(filename);
  });
});
