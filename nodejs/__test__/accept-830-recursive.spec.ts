/**
 * Acceptance tests: Node always graph-loads; recursive aliases load and every alias
 * shares identity (#830).
 */

import { describe, expect, it } from 'vitest';
import {
  load,
  loadAll,
  parseParallel,
  parseParallelAsync,
  safeDump,
  safeLoad,
  safeLoadAll,
} from '../index';

const CONFIG = { threadCount: 4 };

const stream = (documents: string[]): string => documents.map((d) => `--- ${d}\n`).join('');

/** The value with every container numbered, so identity and cycles compare. */
function shape(value: unknown, seen = new Map<object, number>()): unknown {
  if (typeof value !== 'object' || value === null) return [typeof value, String(value)];
  const known = seen.get(value);
  if (known !== undefined) return ['ref', known];
  seen.set(value, seen.size);
  if (value instanceof Set) return ['set', [...value].map((v) => shape(v, seen))];
  return [
    Array.isArray(value) ? 'array' : 'object',
    Object.entries(value).map(([key, item]) => [key, shape(item, seen)]),
  ];
}

const message = (run: () => unknown): string => {
  try {
    run();
  } catch (error) {
    return (error as Error).message;
  }
  throw new Error('expected an error');
};

const CYCLIC = ['&a [*a]', '&a {k: *a}', '&a [1, {back: *a}]', '&a {k: [*a, &b {up: *a, s: *b}]}'];

describe('recursive aliases', () => {
  it.each([safeLoad, load])('%o loads a cycle', (loader) => {
    const list = loader('&a [*a]') as unknown[];
    expect(list[0]).toBe(list);
    const object = loader('&a {k: *a}') as Record<string, unknown>;
    expect(object.k).toBe(object);
  });

  it.each([safeLoadAll, loadAll])('%o loads a cycle in every document', (loader) => {
    const [list, object] = loader('--- &a [*a]\n--- &a {k: *a}\n') as [
      unknown[],
      Record<string, unknown>,
    ];
    expect(list[0]).toBe(list);
    expect(object.k).toBe(object);
  });

  it('round-trips cyclic data', () => {
    const list: unknown[] = [1];
    list.push(list);
    const object: Record<string, unknown> = { items: [] };
    (object.items as unknown[]).push({ owner: object, list: object.items });
    for (const data of [list, object]) {
      expect(shape(safeLoad(safeDump(data)))).toEqual(shape(data));
    }
  });

  it('shares identity between every alias and its anchor', () => {
    const value = safeLoad('[&a {x: 1}, *a, &b [2], *b]') as unknown[];
    expect(value[0]).toBe(value[1]);
    expect(value[2]).toBe(value[3]);
  });

  it('refuses to merge an open anchor', () => {
    expect(() => safeLoad('&a {<<: *a}')).toThrow(/still being defined/);
  });

  it('keeps __proto__ an own property and merges by YAML keys', () => {
    const value = safeLoad('a: &m {__proto__: 1, k: 2}\nb: {<<: *m, k: 3}') as Record<
      string,
      Record<string, unknown>
    >;
    expect(Object.getPrototypeOf(value.b)).toBe(Object.prototype);
    expect(Object.keys(value.b).sort()).toEqual(['__proto__', 'k']);
    expect(value.b.k).toBe(3);
  });
});

describe('parallel loaders', () => {
  it('match safeLoadAll on cyclic documents', async () => {
    const source = stream(CYCLIC);
    const expected = safeLoadAll(source).map((v) => shape(v));
    expect(parseParallel(source, CONFIG).map((v) => shape(v))).toEqual(expected);
    expect((await parseParallelAsync(source, CONFIG)).map((v) => shape(v))).toEqual(expected);
  });

  it('share aliases by identity', () => {
    for (const document of parseParallel(stream(Array(6).fill('[&a {x: 1}, *a]')), CONFIG)) {
      const [first, second] = document as unknown[];
      expect(first).toBe(second);
    }
  });

  it.each([
    ['{1: a, "1": b}', '[1'],
    ['[1', '{1: a, "1": b}'],
  ])('raise the error of the earliest document (%s first)', async (first, last) => {
    const source = stream([first, 'a', 'b', 'c', 'd', last]);
    const expected = message(() => safeLoadAll(source));
    expect(message(() => parseParallel(source, CONFIG))).toBe(expected);
    await expect(parseParallelAsync(source, CONFIG)).rejects.toThrow(expected);
  });
});

describe('limits without anchor copies', () => {
  const nested = `${Array.from({ length: 100 }, (_, i) => `&a${i} [`).join('')}"${'x'.repeat(1_000_000)}"${']'.repeat(100)}`;

  it('loads nested anchored collections that were refused as copies', () => {
    expect(() => safeLoad(nested)).not.toThrow();
    expect(parseParallel(stream([nested, '1', '2', '3']), CONFIG)).toHaveLength(4);
  });

  it('still refuses alias expansion bombs', () => {
    let bomb = 'a0: &a0 [x,x,x,x,x,x,x,x,x]\n';
    for (let i = 1; i <= 8; i += 1) {
      bomb += `a${i}: &a${i} [${Array(9)
        .fill(`*a${i - 1}`)
        .join(',')}]\n`;
    }
    expect(() => safeLoad(bomb)).toThrow(/alias expansion/);
    expect(() => parseParallel(`${stream(['1', '2', '3'])}---\n${bomb}`, CONFIG)).toThrow(
      /alias expansion/
    );
  });
});
