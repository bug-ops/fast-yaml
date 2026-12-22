/**
 * Holdout acceptance tests: member reads by key value keep getter and `__proto__` behaviour (#891).
 */

import { describe, expect, it } from 'vitest';
import { safeDump, safeLoad } from '../index';

describe('member reads (#891)', () => {
  it('runs each getter once, in Object.keys order', () => {
    const calls: string[] = [];
    const value = {};
    for (const key of ['b', 'a\0', '\ud800', '2', '1']) {
      Object.defineProperty(value, key, {
        enumerable: true,
        get: () => {
          calls.push(key);
          return calls.length;
        },
      });
    }
    const dumped = safeDump(value);
    expect(calls).toEqual(Object.keys(value));
    expect(Object.values(safeLoad(dumped) as object).sort()).toEqual([1, 2, 3, 4, 5]);
  });

  it('passes on the exception of a getter unchanged', () => {
    const failure = new RangeError('from the getter');
    const value = {
      get 'a\0b'(): never {
        throw failure;
      },
    };
    let caught: unknown;
    try {
      safeDump({ v: value });
    } catch (error) {
      caught = error;
    }
    expect(caught).toBe(failure);
  });

  // Guard: passes before the change.
  it('writes an own __proto__ member', () => {
    const value = JSON.parse('{"__proto__": 1, "a": 2}') as object;
    expect(safeDump(value)).toBe('__proto__: 1\na: 2\n');
  });
});
