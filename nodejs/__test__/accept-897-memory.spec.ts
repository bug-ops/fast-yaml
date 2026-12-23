/**
 * Acceptance test: a smaller tape record brings the peak of `parseParallelAsync` down (#897).
 */

import { execFileSync } from 'node:child_process';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';

// Linux keeps `ru_maxrss` across `execve`, so a child starts at the peak of the test worker; `VmHWM`
// belongs to the memory of the child alone.
const SCRIPT = `
const fy = require(process.argv[1]);
const peakKiB = () => process.platform === 'linux'
  ? Number(/VmHWM:\\s*(\\d+)/.exec(require('node:fs').readFileSync('/proc/self/status', 'utf8'))[1])
  : process.resourceUsage().maxRSS;
const records = process.argv[3] === 'small'
  ? Array.from({ length: 90000 }, (_, i) => \`---\\nid: \${i}\\nname: item\${i}\\ntags: [a, b]\\nnested: {x: 1, y: [1,2,3]}\\n\`)
  : Array.from({ length: 150000 }, (_, i) => \`- id: \${i}\\n  name: item\${i}\\n  tags: [a, b]\\n  nested: {x: 1, y: [1,2,3]}\\n\`);
const stream = records.join('');
const before = peakKiB();
(async () => {
  const documents = process.argv[2] === 'all'
    ? fy.safeLoadAll(stream)
    : await fy.parseParallelAsync(stream);
  if (documents.length === 0) throw new Error('nothing loaded');
  console.log(peakKiB() - before);
})();
`;

// Load only adds to a peak, so the smallest of a few runs is the closest to what the mode needs.
function peakGrowth(mode: 'all' | 'parallel', shape: 'small' | 'one'): number {
  const addon = resolve(__dirname, '../index.js');
  const runs = Array.from({ length: 3 }, () =>
    Number(execFileSync(process.execPath, ['-e', SCRIPT, addon, mode, shape], { encoding: 'utf8' }))
  );
  return Math.min(...runs);
}

describe.skipIf(process.platform === 'win32')('parseParallelAsync peak memory (#897)', () => {
  it.each(['one', 'small'] as const)(
    'stays within 2.2 times safeLoadAll (%s)',
    (shape) => {
      const baseline = peakGrowth('all', shape);
      const parallel = peakGrowth('parallel', shape);
      expect(parallel / baseline).toBeLessThanOrEqual(2.2);
    },
    300_000
  );
});
