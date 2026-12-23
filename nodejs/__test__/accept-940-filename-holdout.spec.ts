/**
 * Holdout tests: `filename` prefixes resource limits and later documents too (#940).
 */

import { describe, expect, it } from 'vitest';
import { loadAll, safeLoad, safeLoadAll } from '../index';

function messageOf(run: () => unknown): string {
  try {
    run();
  } catch (error) {
    return (error as Error).message;
  }
  throw new Error('nothing was thrown');
}

const filename = 'conf/app.yaml';

describe('filename in load errors (#940)', () => {
  it.each([
    ['the depth limit', safeLoad, 'a: {b: {c: {d: 1}}}', { maxDepth: 2 }],
    ['the document limit', safeLoadAll, '---\na: 1\n---\nb: 2\n', { maxDocuments: 1 }],
    ['an error in a later document', loadAll, 'a: 1\n---\nb: *nowhere\n', {}],
  ])('names the file for %s', (_what, loader, text, options) => {
    const plain = messageOf(() => loader(text, options));
    expect(messageOf(() => loader(text, { ...options, filename }))).toBe(`${filename}: ${plain}`);
  });
});
