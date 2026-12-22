/**
 * Acceptance tests: `safeDump` reads each member by its own key, not by a re-encoded name (#891).
 */

import { describe, expect, it } from 'vitest';
import { safeDump, safeDumpAll, safeLoad } from '../index';

const loneSurrogate = (unit: string) => `a string holds a lone surrogate U+${unit} at position 0`;

describe('keys that do not survive UTF-8 (#891)', () => {
  it('refuses a lone-surrogate key', () => {
    expect(() => safeDump({ '\ud800': 1, b: 2 })).toThrow(loneSurrogate('D800'));
  });

  it('writes a key with a NUL byte as an escape', () => {
    const dumped = safeDump({ 'a\0b': 1 });
    expect(dumped).toBe('"a\\0b": 1\n');
    expect(safeLoad(dumped)).toEqual({ 'a\0b': 1 });
  });

  it('reads members of nested objects and of every document', () => {
    const value = { outer: [{ 'x\0': { '\ufffd': 'deep' } }] };
    expect(safeLoad(safeDump(value))).toEqual(value);
    expect(safeLoad(safeDumpAll([value]))).toEqual(value);
  });

  it('sorts and writes the same keys with sortKeys', () => {
    const dumped = safeDump({ b: 2, 'a\0b': 1, '\ufffd': 3 }, { sortKeys: true });
    expect(safeLoad(dumped)).toEqual({ 'a\0b': 1, b: 2, '\ufffd': 3 });
    expect(dumped.indexOf('a\\0b')).toBeLessThan(dumped.indexOf('b: 2'));
  });

  it('refuses nested lone-surrogate keys before comparing them', () => {
    expect(() => safeDump({ o: { '\udc00': 1, '\udc01': 2 } }, { sortKeys: true })).toThrow(
      loneSurrogate('DC00')
    );
  });
});
