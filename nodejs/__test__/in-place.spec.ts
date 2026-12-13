/**
 * `formatFilesInPlace` overwrites nothing it was not told it may.
 */

import { linkSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { FileErrorKind, formatFilesInPlace } from '../index';

let dir = '';

beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), 'fastyaml-inplace-'));
});

afterEach(() => {
  rmSync(dir, { recursive: true, force: true });
});

function file(name: string, content: string): string {
  const path = join(dir, name);
  writeFileSync(path, content);
  return path;
}

describe('formatFilesInPlace policies', () => {
  it('keeps comments unless told to strip them', () => {
    const path = file('c.yaml', 'a:   1  # keep me\n');
    expect(formatFilesInPlace([path]).changed).toBe(1);
    expect(readFileSync(path, 'utf8')).toBe('a: 1 # keep me\n');
    expect(formatFilesInPlace([path], undefined, { comments: 'strip' }).changed).toBe(1);
    expect(readFileSync(path, 'utf8')).toBe('a: 1\n');
  });

  it('leaves a file with an unplaceable comment untouched', () => {
    const source = '? - a # c\n  - b\n: v\n';
    const path = file('c.yaml', source);
    const refused = formatFilesInPlace([path]);
    expect(refused.errors[0].error.kind).toBe(FileErrorKind.Comments);
    expect(readFileSync(path, 'utf8')).toBe(source);
  });

  it.skipIf(process.platform === 'win32')('refuses symlinks and hard links unless told to', () => {
    const target = file('target.yaml', 'a:   1\n');
    const symlink = join(dir, 'symlink.yaml');
    symlinkSync(target, symlink);
    expect(formatFilesInPlace([symlink]).failed).toBe(1);
    const hardlink = join(dir, 'hard.yaml');
    linkSync(target, hardlink);
    expect(formatFilesInPlace([hardlink]).failed).toBe(1);
    expect(readFileSync(target, 'utf8')).toBe('a:   1\n');
    const allowed = formatFilesInPlace([symlink], undefined, {
      followSymlinks: true,
      hardLinks: 'write',
    });
    expect(allowed.changed).toBe(1);
    expect(readFileSync(target, 'utf8')).toBe('a: 1\n');
  });

  it('rejects unknown policy names', () => {
    // @ts-expect-error -- not a hard link policy
    expect(() => formatFilesInPlace([], undefined, { hardLinks: 'yes' })).toThrow(
      /hardLinks must be/
    );
    // @ts-expect-error -- not a comment policy
    expect(() => formatFilesInPlace([], undefined, { comments: 'yes' })).toThrow(
      /comments must be/
    );
  });
});
