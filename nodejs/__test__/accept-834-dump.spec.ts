/**
 * Acceptance tests: iterators, boxed primitives and weak collections in `safeDump`
 * (#834, #824).
 */

import { describe, expect, it } from 'vitest';
import { safeDump, safeDumpAll, safeLoad } from '../index';

function* numbers(): Generator<number> {
  yield 1;
  yield 2;
}

describe('iterators', () => {
  it('writes a generator as a sequence', () => {
    expect(safeDump(numbers())).toBe('- 1\n- 2\n');
    expect(safeLoad(safeDump({ g: numbers() }))).toEqual({ g: [1, 2] });
    expect(safeLoad(safeDumpAll([numbers()]))).toEqual([1, 2]);
  });

  it.each([
    ['array iterator', () => [1, 2].values()],
    [
      'map iterator',
      () =>
        new Map([
          ['a', 1],
          ['b', 2],
        ]).values(),
    ],
    ['set iterator', () => new Set([1, 2]).values()],
  ])('writes the items of an %s', (_, make) => {
    expect(safeLoad(safeDump(make()))).toEqual([1, 2]);
  });

  it('stops an endless iterator at the node limit', () => {
    function* forever(): Generator<number> {
      for (;;) yield 1;
    }
    expect(() => safeDump(forever())).toThrow(/node/i);
  });

  it('refuses a non-object next() result', () => {
    const iteratorPrototype = Object.getPrototypeOf(Object.getPrototypeOf([].values()));
    // `next` sits on a prototype, so there is no own property that could fail the dump itself.
    const broken = Object.create(iteratorPrototype, { next: { value: () => 1 } });
    const iterator = Object.create(broken);
    expect(() => safeDump(iterator)).toThrow();
  });
});

describe('boxed primitives', () => {
  it('writes the primitive value', () => {
    expect(safeDump([new String('ab'), new Number(5), Object(5n), new Boolean(false)])).toBe(
      '- ab\n- 5\n- 5\n- false\n'
    );
  });
});

describe('values without a YAML representation', () => {
  async function* asynchronous(): AsyncGenerator<number> {
    yield 1;
  }

  it.each([
    ['WeakMap', () => new WeakMap()],
    ['WeakSet', () => new WeakSet()],
    ['Promise', () => Promise.resolve(1)],
    ['Symbol', () => Object(Symbol('s'))],
    ['AsyncIterator', () => asynchronous()],
  ])('refuses a %s', (kind, make) => {
    expect(() => safeDump({ v: make() })).toThrow(
      new RegExp(`cannot serialize to YAML: an? JavaScript ${kind} has no YAML representation`)
    );
  });
});
