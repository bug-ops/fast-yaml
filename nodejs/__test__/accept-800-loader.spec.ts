/**
 * Acceptance tests: a clear load error on unsupported platforms (#800).
 */

import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';

const root = join(__dirname, '..');
const manifest = JSON.parse(readFileSync(join(root, 'package.json'), 'utf8')) as {
  main: string;
  os?: string[];
  cpu?: string[];
  files: string[];
};

/** Requires main.js as `platform`-`arch` beside a native loader that always fails. */
function loadAs(platform: string, arch: string): { message: string; cause: string } {
  const dir = mkdtempSync(join(tmpdir(), 'fastyaml-main-'));
  try {
    copyFileSync(join(root, 'main.js'), join(dir, 'main.js'));
    writeFileSync(join(dir, 'index.js'), "throw new Error('native load failed');\n");
    const script = `
      Object.defineProperty(process, 'platform', { value: ${JSON.stringify(platform)} });
      Object.defineProperty(process, 'arch', { value: ${JSON.stringify(arch)} });
      try {
        require(${JSON.stringify(join(dir, 'main.js'))});
      } catch (error) {
        console.log(JSON.stringify({ message: error.message, cause: String(error.cause?.message) }));
      }
    `;
    return JSON.parse(execFileSync(process.execPath, ['-e', script], { encoding: 'utf8' }));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

describe('package manifest', () => {
  it('enters through main.js and names the supported systems', () => {
    expect(manifest.main).toBe('main.js');
    expect(manifest.files).toContain('main.js');
    expect(manifest.os?.toSorted()).toEqual(['darwin', 'linux', 'win32']);
    expect(manifest.cpu?.toSorted()).toEqual(['arm64', 'x64']);
  });
});

describe('unsupported platform', () => {
  it.each([
    ['freebsd', 'x64'],
    ['linux', 'riscv64'],
    ['win32', 'ia32'],
  ])('names %s-%s and lists the supported targets', (platform, arch) => {
    const { message, cause } = loadAs(platform, arch);
    expect(message).toContain(`no prebuilt binary for ${platform}-${arch}`);
    expect(message).toContain('supported:');
    expect(message).toContain('darwin-arm64');
    expect(cause).toBe('native load failed');
  });

  it('rethrows the original error on a supported platform', () => {
    expect(loadAs('darwin', 'arm64').message).toBe('native load failed');
  });
});

describe('ESM entry', () => {
  it('keeps the named imports', () => {
    const script = "import('./main.js').then((m) => console.log(typeof m.safeLoad))";
    expect(
      execFileSync(process.execPath, ['--input-type=module', '-e', script], {
        cwd: root,
        encoding: 'utf8',
      }).trim()
    ).toBe('function');
    const named = "import { safeLoad } from './main.js'; console.log(typeof safeLoad)";
    expect(
      execFileSync(process.execPath, ['--input-type=module', '-e', named], {
        cwd: root,
        encoding: 'utf8',
      }).trim()
    ).toBe('function');
  });
});
