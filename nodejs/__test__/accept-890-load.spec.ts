/**
 * Acceptance guards: the leaner `safeLoadAll` builder of #890 keeps what it loads. The load-time
 * target is measured outside the suite, so these pass before the change.
 */

import { describe, expect, it } from 'vitest';
import { safeLoad, safeLoadAll } from '../index';

type Node = Record<string, unknown>;

describe('sequences built at close (#890)', () => {
  it('keeps the identity and length of a sequence its own item refers to', () => {
    const list = safeLoad('&a [1, *a, 3]') as unknown[];
    expect(list).toHaveLength(3);
    expect(list[1]).toBe(list);
    expect([list[0], list[2]]).toEqual([1, 3]);
  });

  it('resolves recursive aliases from nested containers, several times', () => {
    const list = safeLoad('&a\n- x: *a\n- [*a, *a]\n- y\n') as [{ x: unknown }, unknown[], string];
    expect(list).toHaveLength(3);
    expect(list[0].x).toBe(list);
    expect(list[1][0]).toBe(list);
    expect(list[1][1]).toBe(list);
    expect(list[2]).toBe('y');
  });

  it('keeps empty and aliased sequences', () => {
    const [first, second] = safeLoadAll('- &e []\n- *e\n--- []\n') as [unknown[][], unknown[]];
    expect(first).toEqual([[], []]);
    expect(first[1]).toBe(first[0]);
    expect(second).toEqual([]);
  });
});

describe('mappings that turn from string keys to mixed keys (#890)', () => {
  it('keeps the first position and the last value of a repeated key', () => {
    const loaded = safeLoad('a: 1\nb: 2\n3: c\na: 4\n3: d\n') as Node;
    expect(loaded).toEqual({ a: 4, b: 2, '3': 'd' });
  });

  it('merges into a mapping with mixed keys', () => {
    const loaded = safeLoad('base: &b {a: 1, 2: two}\nm:\n  k: v\n  true: t\n  <<: *b\n') as Node;
    expect(loaded.m).toEqual({ k: 'v', true: 't', a: 1, '2': 'two' });
  });

  it.each([
    ['a number after its string', "'1': x\n1: y\n"],
    ['a string after its number', "k: 0\n1: x\n'1': y\n"],
  ])('treats %s the same as before', (_label, source) => {
    expect(() => safeLoadAll(source)).toThrow('the same');
  });
});

describe('strings on both sides of the inline length (#902)', () => {
  // The loader holds a string of up to 22 bytes inline and a longer one behind a pointer.
  const texts = [
    '',
    'a'.repeat(22),
    'b'.repeat(23),
    'é'.repeat(11),
    'é'.repeat(12),
    'c'.repeat(300),
  ];

  it.each(texts)('keeps %j as a value, a key, an alias and a merged entry', (text) => {
    const quoted = JSON.stringify(text);
    const loaded = safeLoad(
      `base: &b {${quoted}: &v ${quoted}}\nalias: *v\nmerged: {<<: *b}\nset: !!set {${quoted}}\n`
    ) as { base: Node; alias: string; merged: Node; set: Node };
    expect(loaded.base).toEqual({ [text]: text });
    expect(loaded.alias).toBe(text);
    expect(loaded.merged).toEqual({ [text]: text });
    expect(Object.keys(loaded.set)).toEqual([text]);
  });

  it.each(texts)('refuses %j beside a number of the same property name', (text) => {
    const quoted = JSON.stringify(`${text}1`);
    expect(() => safeLoad(`${quoted}: a\n'1': b\n1: c\n`)).toThrow('the same');
  });
});
