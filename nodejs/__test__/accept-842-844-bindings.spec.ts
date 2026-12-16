/**
 * Acceptance tests: loader error messages (#842), values with hidden state in `safeDump` (#843)
 * and streams without documents (#844).
 */

import { describe, expect, it } from 'vitest';
import {
  loadAll,
  parseParallel,
  parseParallelAsync,
  safeDump,
  safeDumpAll,
  safeLoad,
  safeLoadAll,
} from '../index';

function messageOf(run: () => unknown): string {
  try {
    run();
  } catch (error) {
    return (error as Error).message;
  }
  throw new Error('nothing was thrown');
}

describe('loader errors (#842)', () => {
  it('have the same message on the synchronous and the asynchronous path', async () => {
    const source = '? [1]\n: 2\n';
    const expected = await parseParallelAsync(source).then(
      () => 'nothing was thrown',
      (error: Error) => error.message
    );
    expect(expected).toMatch(/complex keys/);
    for (const load of [safeLoad, safeLoadAll, loadAll, parseParallel]) {
      expect(messageOf(() => load(source))).toBe(expected);
    }
  });
});

describe('safeDump of values with hidden state (#843)', () => {
  const epoch = '"1970-01-01T00:00:00.000Z"\n';

  it('writes a Date as its ISO 8601 string', () => {
    expect(safeDump(new Date(0))).toBe(epoch);
    expect(safeDumpAll([new Date(0)])).toContain(epoch);
    const date = new Date(Date.UTC(2026, 11, 16, 1, 2, 3, 4));
    expect(safeLoad(safeDump(date))).toBe(date.toISOString());
    expect(safeLoad(safeDump({ created: [date] }))).toEqual({ created: [date.toISOString()] });
  });

  it('does not call the own methods of a Date', () => {
    const date = Object.assign(new Date(0), {
      getTime: () => 1,
      toISOString: () => 'forged',
    });
    expect(safeDump(date)).toBe(epoch);
  });

  it.each([
    ['an invalid Date', () => new Date(Number.NaN)],
    ['a WeakRef', () => new WeakRef({})],
    ['an async iterable', () => ({ [Symbol.asyncIterator]() {} })],
  ])('throws for %s', (_, make) => {
    expect(() => safeDump(make())).toThrow(/cannot serialize to YAML/);
    expect(() => safeDump({ nested: [make()] })).toThrow(/cannot serialize to YAML/);
  });

  it('prefers the synchronous iterator of a value that has both', () => {
    const both = {
      [Symbol.asyncIterator]() {},
      *[Symbol.iterator]() {
        yield 1;
      },
    };
    expect(safeDump(both)).toBe('- 1\n');
  });
});

describe('streams without documents (#844)', () => {
  const blank = ['', '  \n', '# c\n', '...\n', '# c\n...\n', '\u{FEFF}'];

  it.each(blank)('load as no document: %j', async (source) => {
    expect(safeLoadAll(source)).toEqual([]);
    expect(loadAll(source)).toEqual([]);
    expect(parseParallel(source)).toEqual([]);
    expect(await parseParallelAsync(source)).toEqual([]);
    expect(safeLoad(source)).toBeNull();
  });

  it('keeps one null document for a document marker', async () => {
    expect(safeLoadAll('---\n')).toEqual([null]);
    expect(parseParallel('---\n')).toEqual([null]);
    expect(await parseParallelAsync('---\n')).toEqual([null]);
  });
});
