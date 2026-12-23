/**
 * Holdout test: the typings state the size limits in binary units (#947).
 */

import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';

describe('typings wording (#947)', () => {
  it('states the size limits in MiB', () => {
    const typings = readFileSync(resolve(__dirname, '../index.d.ts'), 'utf8');
    expect(typings).not.toMatch(/100 ?MB\b/);
    expect(typings).toMatch(/100 MiB/);
  });
});
