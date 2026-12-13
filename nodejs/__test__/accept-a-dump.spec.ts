/**
 * Acceptance tests for the shared dump walker: #792, #822 and #374.
 */

import { describe, expect, it } from 'vitest';
import { safeDump } from '../index';

function nestedArray(depth: number): unknown {
  let value: unknown = 1;
  for (let i = 0; i < depth; i += 1) {
    value = [value];
  }
  return value;
}

describe('safeDump walker policy', () => {
  it('passes exactly 256 levels and fails at 257 without a circular-reference hint', () => {
    expect(() => safeDump(nestedArray(256))).not.toThrow();
    expect(() => safeDump(nestedArray(257))).toThrow(/depth/);
    expect(() => safeDump(nestedArray(257))).not.toThrow(/circular reference/);
  });

  it('words colliding set members the same as Python', () => {
    expect(() => safeDump(new Set([[1], [1]]))).toThrow(
      'cannot serialize to YAML: two set members are the same YAML value'
    );
  });

  it('emits anchors and aliases for cycles', () => {
    const list: unknown[] = [1];
    list.push(list);
    const object: Record<string, unknown> = { b: 1 };
    object.a = object;
    const first: unknown[] = [];
    first.push([first]);

    for (const value of [list, object, first, new Map([['k', list]])]) {
      for (const options of [{}, { defaultFlowStyle: true, sortKeys: true }]) {
        const out = safeDump(value, options);
        expect(out).toContain('&anchor');
        expect(out).toContain('*anchor');
      }
    }
  });

  it('raises a cyclic-key error for a back-edge through a Map key or Set member', () => {
    const key: unknown[] = [];
    key.push(key);
    for (const value of [new Map([[key, 1]]), new Set([key])]) {
      expect(() => safeDump(value)).toThrow(/cycl/i);
    }
  });
});
