/**
 * Acceptance tests: `safeDump` reads each member by its own key, not by a re-encoded name (#891).
 */

import { describe, expect, it } from 'vitest';
import { safeDump, safeDumpAll, safeLoad } from '../index';

const DUPLICATE = 'two mapping keys are the same YAML key';

describe('keys that do not survive UTF-8 (#891)', () => {
  it('writes the value of a lone-surrogate key', () => {
    expect(safeDump({ '\ud800': 1, b: 2 })).toBe('\ufffd: 1\nb: 2\n');
  });

  it('writes a key with a NUL byte as an escape', () => {
    const dumped = safeDump({ 'a\0b': 1 });
    expect(dumped).toBe('"a\\0b": 1\n');
    expect(safeLoad(dumped)).toEqual({ 'a\0b': 1 });
  });

  it('reads members of nested objects and of every document', () => {
    const value = { outer: [{ 'x\0': { '\udc00': 'deep' } }] };
    const expected = { outer: [{ 'x\0': { '\ufffd': 'deep' } }] };
    expect(safeLoad(safeDump(value))).toEqual(expected);
    expect(safeLoad(safeDumpAll([value]))).toEqual(expected);
  });

  it('sorts and writes the same keys with sortKeys', () => {
    const dumped = safeDump({ b: 2, 'a\0b': 1, '\ud800': 3 }, { sortKeys: true });
    expect(safeLoad(dumped)).toEqual({ 'a\0b': 1, b: 2, '\ufffd': 3 });
    expect(dumped.indexOf('a\\0b')).toBeLessThan(dumped.indexOf('b: 2'));
  });

  // Guard: passes before the change, as does the nested case below.
  it('rejects two keys that are written alike', () => {
    expect(() => safeDump({ '\ud800': 1, '\ud801': 2 })).toThrow(DUPLICATE);
  });

  it('rejects them when nested', () => {
    expect(() => safeDump({ o: { '\ud800': 1, '\ud801': 2 } }, { sortKeys: true })).toThrow(
      DUPLICATE
    );
  });
});
