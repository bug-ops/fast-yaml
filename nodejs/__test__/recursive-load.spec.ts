/** Edge behaviour of the graph loader that the acceptance tests leave open (#830). */

import { describe, expect, it } from 'vitest';
import { parseParallel, safeDump, safeDumpAll, safeLoad, safeLoadAll } from '../index';

const COMPLEX = /complex keys/;

describe('complex keys', () => {
  it('are reported after a syntax error later in the stream', () => {
    expect(() => safeLoad('{[1]: 2}\n---\n[')).toThrow(/YAML parse error/);
  });

  it('in a later document do not fail safeLoad', () => {
    expect(safeLoad('a\n---\n{[1]: 2}')).toBe('a');
    expect(() => safeLoadAll('a\n---\n{[1]: 2}')).toThrow(COMPLEX);
  });
});

describe('merges', () => {
  it('take a sequence once the cycle it refers to is closed', () => {
    const value = safeLoad('x: &a {k: &s [*a]}\ny: {<<: *s}') as Record<string, unknown>;
    expect(Object.keys(value.y as object)).toEqual(['k']);
  });

  it('refuse a sequence whose cycle is still open', () => {
    expect(() => safeLoad('&a {k: &s [*a], m: {<<: *s}}')).toThrow(/still being defined/);
  });
});

describe('merge sources', () => {
  it.each([
    ['inline', 'a: {<<: {x: 1}}'],
    ['inline in a sequence', 'a: {<<: [{x: 1}]}'],
    ['anchored sequence', 's: &s [{x: 1}]\na: {<<: *s}'],
    ['anchored in a sequence', 's: [&m {x: 1}]\na: {<<: *m}'],
  ])('keep their entries (%s)', (_, source) => {
    expect((safeLoad(source) as { a: unknown }).a).toEqual({ x: 1 });
  });

  it('refuse a sequence with a scalar item', () => {
    expect(() => safeLoad('<<: [{a: 1}, 2]')).toThrow(/YAML parse error/);
  });
});

describe('blank streams', () => {
  it.each(['', ' ', '\n'])('parse in parallel like safeLoadAll (%o)', (source) => {
    expect(parseParallel(source)).toEqual(safeLoadAll(source));
  });
});

describe('a one-shot iterator', () => {
  const CONSUMED = /iterator is referenced twice/;
  const numbers = function* () {
    yield 1;
  };

  it('referenced twice is refused instead of dumped empty', () => {
    const it = numbers();
    expect(() => safeDump([it, it])).toThrow(CONSUMED);
  });

  it('shared by two documents is refused', () => {
    const it = numbers();
    expect(() => safeDumpAll([it, it])).toThrow(CONSUMED);
  });

  it('that yields itself is refused', () => {
    const it: Generator<unknown> = (function* () {
      yield it;
    })();
    expect(() => safeDump(it)).toThrow(CONSUMED);
  });

  it('behind an iterable is refused the second time', () => {
    const it = numbers();
    const shared = { [Symbol.iterator]: () => it };
    expect(() => safeDump([shared, shared])).toThrow(CONSUMED);
  });

  it('leaves re-iterable objects alone', () => {
    const bag = { [Symbol.iterator]: () => [1].values() };
    expect(safeDump([bag, bag])).toBe('- - 1\n- - 1\n');
  });
});

describe('a document of non-YAML white space', () => {
  it.each(['\u00a0', '\u3000'])('is content (%o)', (source) => {
    expect(safeLoadAll(source)).toEqual([source]);
    expect(parseParallel(source)).toEqual([source]);
  });
});

describe('an endless iterator of large strings', () => {
  it('is refused and closed', () => {
    let closed = false;
    const endless = function* () {
      try {
        const text = 'x'.repeat(1 << 20);
        for (;;) yield text;
      } finally {
        closed = true;
      }
    };
    expect(() => safeDump(endless())).toThrow(/output size/);
    expect(closed).toBe(true);
  });
});
