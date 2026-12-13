/**
 * Acceptance tests for the diagnostic cap (#804).
 */

import { describe, expect, it } from 'vitest';
import { lint } from '../index';

const noisy = Array.from({ length: 5000 }, (_, i) => `k${i}:   v  \n`).join('');

describe('lint maxDiagnostics', () => {
  it('caps at 10000 plus a summary by default', () => {
    expect(lint(noisy)).toHaveLength(10_001);
  });

  it('keeps the first N diagnostics', () => {
    const uncapped = lint(noisy, { maxDiagnostics: 100_000 });
    const capped = lint(noisy, { maxDiagnostics: 5 });
    expect(capped).toHaveLength(6);
    expect(capped.slice(0, 5)).toEqual(uncapped.slice(0, 5));
  });

  it.each([0, -1, 1.5, Number.MAX_SAFE_INTEGER + 2])('rejects %s', (maxDiagnostics) => {
    expect(() => lint('a: 1\n', { maxDiagnostics })).toThrow(/maxDiagnostics/);
  });
});
