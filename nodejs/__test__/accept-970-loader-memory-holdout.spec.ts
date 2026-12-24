/** Holdout tests of the loader memory changes (#970, #974). Regression guards. */

import { describe, expect, it } from 'vitest';
import { parseParallel, parseParallelAsync, safeLoadAll } from '../index';

const LOADERS: ReadonlyArray<readonly [string, (input: string) => unknown]> = [
  ['safeLoadAll', safeLoadAll],
  ['parseParallel', (input) => parseParallel(input, { threadCount: 4 })],
  ['parseParallelAsync', (input) => parseParallelAsync(input, { threadCount: 4 })],
];

describe.each(LOADERS)('%s', (_name, load) => {
  it('merges an anchored sequence defined long before its use', async () => {
    const filler = Array.from({ length: 2000 }, (_, i) => `- {n: ${i}}\n`).join('');
    const [value] = (await load(
      `- &s [{a: 1}]\n- &m {b: 2}\n${filler}- {<<: *s}\n- {<<: *m}\n`
    )) as [unknown[]];
    expect(value.at(-2)).toEqual({ a: 1 });
    expect(value.at(-1)).toEqual({ b: 2 });
  });

  it('keeps the identity of an alias to a finished sequence inside a finished one', async () => {
    const [value] = (await load('- [&s [1], {k: *s}]\n- *s\n')) as [
      [[unknown[], { k: unknown }], unknown],
    ];
    expect(value[0][1].k).toBe(value[0][0]);
    expect(value[1]).toBe(value[0][0]);
  });
});
