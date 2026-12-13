/**
 * Acceptance tests for batch comment policy (#764) and `baseDir` (#826).
 */

import { mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, sep } from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { formatFiles, formatFilesInPlace } from '../index';

const US_001 =
  '# service config\nname:   demo   # inline note\nitems:\n  - a\n  # keep this\n  - b\n';
const US_001_FORMATTED =
  '# service config\nname: demo # inline note\nitems:\n  - a\n  # keep this\n  - b\n';

let dir = '';

beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), 'fastyaml-accept-'));
});

afterEach(() => {
  rmSync(dir, { recursive: true, force: true });
});

function file(name: string, content = 'a:    1\n'): string {
  const path = join(dir, name);
  mkdirSync(join(path, '..'), { recursive: true });
  writeFileSync(path, content);
  return path;
}

describe('comment policy', () => {
  it('keeps comments by default', () => {
    const [result] = formatFiles([file('c.yaml', US_001)]);
    expect(result).toMatchObject({ status: 'formatted', content: US_001_FORMATTED });
  });

  it('strips on request and refuses the removed "reject" value', () => {
    const path = file('c.yaml', 'a:    1 # c\n');
    expect(() => formatFilesInPlace([path], undefined, { comments: 'reject' as 'strip' })).toThrow(
      /comments/
    );
    expect(readFileSync(path, 'utf8')).toBe('a:    1 # c\n');
    expect(formatFilesInPlace([path], undefined, { comments: 'strip' }).changed).toBe(1);
    expect(readFileSync(path, 'utf8')).toBe('a: 1\n');
  });
});

describe('formatFilesInPlace baseDir', () => {
  it.each(['missing', 'a-file'])('throws before touching a file when the base is %s', (name) => {
    file('a-file');
    const path = file('a.yaml');
    expect(() => formatFilesInPlace([path], undefined, { baseDir: join(dir, name) })).toThrow(
      /base/i
    );
    expect(readFileSync(path, 'utf8')).toBe('a:    1\n');
  });

  it.skipIf(process.platform === 'win32').each(['outside', 'dotdot', 'linked-dir', 'linked-file'])(
    'refuses a target that is %s',
    (kind) => {
      const base = join(dir, 'base');
      mkdirSync(join(base, 'sub'), { recursive: true });
      const victim = file('outside/a.yaml');
      let target = victim;
      if (kind === 'dotdot') {
        target = [base, 'sub', '..', '..', 'outside', 'a.yaml'].join(sep);
      } else if (kind === 'linked-dir') {
        symlinkSync(join(dir, 'outside'), join(base, 'd'));
        target = join(base, 'd', 'a.yaml');
      } else if (kind === 'linked-file') {
        target = join(base, 'f.yaml');
        symlinkSync(victim, target);
      }
      const inside = file('base/sub/in.yaml');
      const result = formatFilesInPlace([target, inside], undefined, {
        baseDir: base,
        followSymlinks: true,
      });
      expect(result).toMatchObject({ failed: 1, changed: 1 });
      expect(readFileSync(victim, 'utf8')).toBe('a:    1\n');
    }
  );
});
