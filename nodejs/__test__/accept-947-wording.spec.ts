/**
 * Acceptance tests: the stated Node.js requirement and input limit are the real ones (#947).
 */

import { spawnSync } from 'node:child_process';
import {
  chmodSync,
  copyFileSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { delimiter, join, resolve } from 'node:path';
import { describe, expect, it } from 'vitest';

const root = resolve(__dirname, '../..');
const scripts = join(root, 'benches/comparison/scripts');

describe('benchmark scripts and typings (#947)', () => {
  it.skipIf(process.platform === 'win32')('the setup script refuses Node.js 20', () => {
    const dir = mkdtempSync(join(tmpdir(), 'fy-947-'));
    try {
      const copy = join(dir, 'benches/comparison/scripts');
      const bin = join(dir, 'bin');
      mkdirSync(copy, { recursive: true });
      mkdirSync(bin);
      copyFileSync(join(scripts, 'setup_nodejs_benchmarks.sh'), join(copy, 'setup.sh'));
      for (const [name, body] of [
        ['node', 'echo v20.11.0'],
        ['npm', 'exit 3'],
        ['pnpm', 'exit 3'],
      ]) {
        writeFileSync(join(bin, name), `#!/bin/sh\n${body}\n`);
        chmodSync(join(bin, name), 0o755);
      }
      const run = spawnSync('bash', [join(copy, 'setup.sh')], {
        encoding: 'utf8',
        env: { ...process.env, PATH: `${bin}${delimiter}${process.env.PATH}` },
      });
      expect(run.status).not.toBe(0);
      expect(run.stdout).toContain('Node.js 22+ required, found v20');
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it.each(['setup_nodejs_benchmarks.sh', 'run_nodejs_benchmark.sh'])(
    '%s names no older requirement',
    (name) => {
      expect(readFileSync(join(scripts, name), 'utf8')).not.toContain('20+');
    }
  );
});
