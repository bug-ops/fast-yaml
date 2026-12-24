/**
 * Acceptance tests: freeing merge sources and handles early leaves what every loader returns
 * unchanged (#970, #974). These are regression guards: they pass before the change.
 */

import { describe, expect, it } from 'vitest';
import { parseParallel, parseParallelAsync, safeLoadAll } from '../index';

const LOADERS: ReadonlyArray<readonly [string, (input: string) => unknown]> = [
  ['safeLoadAll', safeLoadAll],
  ['parseParallel', (input) => parseParallel(input, { threadCount: 4 })],
  ['parseParallelAsync', (input) => parseParallelAsync(input, { threadCount: 4 })],
];

/** Each input is loaded as several documents, so that the parallel loaders split it. */
const twice = (document: string): string => `---\n${document}---\n${document}`;

describe.each(LOADERS)('%s', (_name, load) => {
  it.each([
    ['an anchored mapping', '- &b {a: 1}\n- {<<: *b, c: 2}\n', [{ a: 1 }, { a: 1, c: 2 }]],
    [
      'an anchored sequence with plain items',
      '- &s [{a: 1}, {b: 2}]\n- {<<: *s}\n- *s\n',
      [[{ a: 1 }, { b: 2 }], { a: 1, b: 2 }, [{ a: 1 }, { b: 2 }]],
    ],
    ['an inline sequence', '- {<<: [{a: 1}, {b: 2}], c: 3}\n', [{ a: 1, b: 2, c: 3 }]],
    ['a merge inside a merge source', '- {<<: {<<: {a: 1}, b: 2}, c: 3}\n', [{ a: 1, b: 2, c: 3 }]],
    [
      'a container inside a merge source',
      '- {<<: [{a: [{b: 1}]}]}\n- {c: 1}\n',
      [{ a: [{ b: 1 }] }, { c: 1 }],
    ],
    [
      'an anchored mapping inside a merge source',
      '- {<<: {a: &m {x: 1}}}\n- {<<: *m, y: 2}\n',
      [{ a: { x: 1 } }, { x: 1, y: 2 }],
    ],
  ])('merges through %s', async (_case, document, expected) => {
    expect(await load(twice(document))).toEqual([expected, expected]);
  });

  it('keeps the identity of recursive aliases to an open sequence', async () => {
    const [value] = (await load(twice('&a [[*a], {k: *a}]\n'))) as [[[unknown], { k: unknown }]];
    expect(value[0][0]).toBe(value);
    expect(value[1].k).toBe(value);
  });
});
