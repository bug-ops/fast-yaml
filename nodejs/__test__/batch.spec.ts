import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import type { BatchConfig } from '../index.js';
import { formatFiles, formatFilesInPlace, processFiles } from '../index.js';

describe('Batch Processing', () => {
  let tmpDir: string;
  let testFiles: string[];

  beforeEach(() => {
    tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'batch-test-'));
    testFiles = [];
    for (let i = 0; i < 5; i++) {
      const filePath = path.join(tmpDir, `file${i}.yaml`);
      fs.writeFileSync(filePath, `key${i}: value${i}\n`);
      testFiles.push(filePath);
    }
  });

  afterEach(() => {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  });

  describe('processFiles', () => {
    it('should process valid files', () => {
      const result = processFiles(testFiles);
      expect(result.total).toBe(5);
      expect(result.success).toBe(5);
      expect(result.failed).toBe(0);
      expect(result.errors).toHaveLength(0);
    });

    it('should handle invalid files', () => {
      const invalidPath = path.join(tmpDir, 'invalid.yaml');
      fs.writeFileSync(invalidPath, 'invalid: [\n');

      const result = processFiles([...testFiles, invalidPath]);
      expect(result.total).toBe(6);
      expect(result.success).toBe(5);
      expect(result.failed).toBe(1);
      expect(result.errors).toHaveLength(1);
    });

    it('should handle empty array', () => {
      const result = processFiles([]);
      expect(result.total).toBe(0);
      expect(result.failed).toBe(0);
    });

    it('should accept config', () => {
      const config: BatchConfig = { workers: 2 };
      const result = processFiles(testFiles, config);
      expect(result.success).toBe(5);
    });

    it('should handle nonexistent files', () => {
      const result = processFiles(['/nonexistent/file.yaml']);
      expect(result.total).toBe(1);
      expect(result.failed).toBe(1);
    });

    it('should calculate duration', () => {
      const result = processFiles(testFiles);
      expect(result.durationMs).toBeGreaterThanOrEqual(0);
    });
  });

  describe('formatFiles', () => {
    it('should format valid files', () => {
      const results = formatFiles(testFiles);
      expect(results).toHaveLength(5);
      for (const r of results) {
        expect(r.status).toBe('formatted');
      }
    });

    it('should preserve explicit tags', () => {
      const taggedPath = path.join(tmpDir, 'tagged.yaml');
      fs.writeFileSync(taggedPath, 'a: !!str 1\nb: !custom x\n');
      const [r] = formatFiles([taggedPath]);
      expect(r).toMatchObject({ status: 'formatted' });
      const content = r.status === 'formatted' ? r.content : '';
      expect(content).toContain('a: !!str 1');
      expect(content).toContain('b: !custom x');
    });

    it('should handle invalid files', () => {
      const invalidPath = path.join(tmpDir, 'invalid.yaml');
      fs.writeFileSync(invalidPath, 'invalid: [\n');

      const results = formatFiles([invalidPath]);
      expect(results).toHaveLength(1);
      expect(results[0]).toEqual({
        status: 'failed',
        path: invalidPath,
        error: { kind: 'parse', message: expect.any(String) },
      });
      expect(results[0]).not.toHaveProperty('content');
    });

    it('should handle empty array', () => {
      const results = formatFiles([]);
      expect(results).toHaveLength(0);
    });

    it('should accept config', () => {
      const config: BatchConfig = { indent: 4 };
      const results = formatFiles(testFiles, config);
      expect(results).toHaveLength(5);
    });

    it('should keep comments unless asked to strip them', () => {
      const commented = path.join(tmpDir, 'commented.yaml');
      fs.writeFileSync(commented, '# head\nkey:   value # tail\n');
      const content = (comments?: 'keep' | 'strip') => {
        const [r] = formatFiles([commented], undefined, { comments });
        return r.status === 'formatted' ? r.content : r.error.message;
      };

      expect(content()).toBe('# head\nkey: value # tail\n');
      expect(content('keep')).toBe('# head\nkey: value # tail\n');
      expect(content('strip')).toBe('key: value\n');
    });

    it('should reject an unknown comments option', () => {
      expect(() => formatFiles([], undefined, { comments: 'drop' as never })).toThrow(
        "comments must be 'keep' or 'strip'"
      );
    });

    it('should not modify files', () => {
      const unformattedPath = path.join(tmpDir, 'unformatted.yaml');
      fs.writeFileSync(unformattedPath, 'key:     value\n');
      const original = fs.readFileSync(unformattedPath, 'utf-8');

      formatFiles([unformattedPath]);

      const after = fs.readFileSync(unformattedPath, 'utf-8');
      expect(after).toBe(original);
    });
  });

  describe('formatFilesInPlace', () => {
    it('should format files in place', () => {
      const result = formatFilesInPlace(testFiles);
      expect(result.total).toBe(5);
      expect(result.success).toBe(5);
      expect(result.failed).toBe(0);
    });

    it('should track changed files', () => {
      const unformattedPath = path.join(tmpDir, 'unformatted.yaml');
      fs.writeFileSync(unformattedPath, 'key:     value\n');

      const result = formatFilesInPlace([unformattedPath]);
      expect(result.total).toBe(1);
      expect(result.success).toBe(1);
    });

    it('should handle empty array', () => {
      const result = formatFilesInPlace([]);
      expect(result.total).toBe(0);
    });

    it('should accept config', () => {
      const config: BatchConfig = { indent: 4 };
      const result = formatFilesInPlace(testFiles, config);
      expect(result.success).toBe(5);
    });

    it('should handle nonexistent files', () => {
      const result = formatFilesInPlace(['/nonexistent/file.yaml']);
      expect(result.total).toBe(1);
      expect(result.failed).toBe(1);
    });

    it('should format hard-link and symlink names of one file among many targets', (ctx) => {
      const distinct: string[] = [];
      for (let i = 0; i < 10; i++) {
        const file = path.join(tmpDir, `distinct${i}.yaml`);
        fs.writeFileSync(file, `key${i}:     value${i}\nnested:    {a: ${i}, b: 2}\n`);
        distinct.push(file);
      }
      const hardlink = path.join(tmpDir, 'hardlink.yaml');
      const symlink = path.join(tmpDir, 'symlink.yaml');
      try {
        fs.linkSync(distinct[0], hardlink);
        fs.symlinkSync(distinct[0], symlink);
      } catch (err) {
        if (process.env.CI) {
          throw err;
        }
        ctx.skip();
      }

      const targets = [...distinct, hardlink, symlink];
      const result = formatFilesInPlace(targets, undefined, {
        hardLinks: 'write',
        followSymlinks: true,
      });

      expect(result.total).toBe(targets.length);
      expect(result.success).toBe(targets.length);
      expect(result.failed).toBe(0);
      expect(result.errors).toEqual([]);
      distinct.forEach((file, i) => {
        expect(fs.readFileSync(file, 'utf8')).toBe(
          `key${i}: value${i}\nnested:\n  a: ${i}\n  b: 2\n`
        );
      });
      expect(fs.readFileSync(hardlink, 'utf8')).toBe(fs.readFileSync(distinct[0], 'utf8'));
      expect(fs.readFileSync(symlink, 'utf8')).toBe(fs.readFileSync(distinct[0], 'utf8'));
      expect(fs.lstatSync(symlink).isSymbolicLink()).toBe(true);
      if (process.platform !== 'win32') {
        expect(fs.statSync(hardlink).ino).toBe(fs.statSync(distinct[0]).ino);
      }
    });
  });

  describe('BatchConfig', () => {
    it('reports a per-file error for files larger than maxInputBytes', () => {
      const big = path.join(tmpDir, 'big.yaml');
      fs.writeFileSync(big, `key: ${'x'.repeat(200)}\n`);
      const result = processFiles([big], { maxInputBytes: 64 });
      expect(result.total).toBe(1);
      expect(result.failed).toBe(1);
      expect(result.errors[0].path).toBe(big);
      expect(result.errors[0].error.kind).toBe('limit');
      expect(result.errors[0].error.message).toMatch(/exceeds maximum allowed 64 bytes/);
    });

    it('reports a per-file error for files over maxDocuments', () => {
      const many = path.join(tmpDir, 'many.yaml');
      fs.writeFileSync(many, '---\na: 1\n'.repeat(5));
      const result = processFiles([many], { maxDocuments: 3 });
      expect(result.failed).toBe(1);
      expect(result.errors[0].error.kind).toBe('limit');
      expect(result.errors[0].error.message).toMatch(/document count exceeds 3/);
    });

    it('should accept all options', () => {
      const config: BatchConfig = {
        workers: 4,
        maxInputBytes: 50 * 1024 * 1024,
        indent: 4,
      };
      const result = processFiles(testFiles, config);
      expect(result.success).toBe(5);
    });
  });

  describe('Edge cases', () => {
    it('should handle unicode content', () => {
      const unicodePath = path.join(tmpDir, 'unicode.yaml');
      fs.writeFileSync(unicodePath, 'chinese: 中文\n', 'utf-8');
      const result = processFiles([unicodePath]);
      expect(result.success).toBe(1);
    });

    it('should handle large files', () => {
      const largePath = path.join(tmpDir, 'large.yaml');
      const content = 'key: value\n'.repeat(100_000);
      fs.writeFileSync(largePath, content);
      const result = processFiles([largePath]);
      expect(result.success).toBe(1);
    });

    it('should handle many files', () => {
      const manyFiles: string[] = [];
      for (let i = 0; i < 100; i++) {
        const filePath = path.join(tmpDir, `many${i}.yaml`);
        fs.writeFileSync(filePath, `id: ${i}\n`);
        manyFiles.push(filePath);
      }
      const result = processFiles(manyFiles);
      expect(result.total).toBe(100);
      expect(result.success).toBe(100);
    });

    it('should handle empty files', () => {
      const emptyPath = path.join(tmpDir, 'empty.yaml');
      fs.writeFileSync(emptyPath, '');
      const result = processFiles([emptyPath]);
      expect(result.total).toBe(1);
    });

    it('should handle paths with spaces', () => {
      const spacePath = path.join(tmpDir, 'file with spaces.yaml');
      fs.writeFileSync(spacePath, 'key: value\n');
      const result = processFiles([spacePath]);
      expect(result.success).toBe(1);
    });
  });
});
