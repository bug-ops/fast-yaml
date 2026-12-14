import { describe, test } from 'vitest';
import { parseParallel, safeLoad, safeLoadAll } from '../index';

const documents = Array.from(
  { length: 2000 },
  (_, i) => `---\nid: ${i}\nbase: &b {a: 1, b: [x, y, z]}\ncopy: *b\nmerged: {<<: *b, c: ${i}}\n`
).join('');
const aliased = `defs: &d {name: n, tags: [a, b, c]}\nrows:\n${'- *d\n'.repeat(5000)}`;

describe('loaders', () => {
  test('safeLoadAll - 2K documents with anchors and merges', async ({ bench }) => {
    await bench('safeLoadAll - 2K documents', () => {
      safeLoadAll(documents);
    }).run();
  });

  test('parseParallel - 2K documents with anchors and merges', async ({ bench }) => {
    await bench('parseParallel - 2K documents', () => {
      parseParallel(documents, { threadCount: 4 });
    }).run();
  });

  test('safeLoad - 5K aliases of one mapping', async ({ bench }) => {
    await bench('safeLoad - 5K aliases', () => {
      safeLoad(aliased);
    }).run();
  });
});
