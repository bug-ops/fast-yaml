/**
 * Values `safeDump` cannot represent are rejected, and `safeDumpAll` is bounded before converting.
 */

import { runInNewContext } from 'node:vm';
import { describe, expect, it } from 'vitest';
import { safeDump, safeDumpAll } from '../index';

describe('safeDump rejects values with no YAML form', () => {
  it.each([
    ['TypedArray', new Uint8Array([1, 2])],
    ['TypedArray', new Float64Array([1.5])],
    ['Buffer', Buffer.from('hi')],
    ['DataView', new DataView(new ArrayBuffer(1))],
    ['ArrayBuffer', new ArrayBuffer(2)],
    ['SharedArrayBuffer', new SharedArrayBuffer(2)],
    ['RegExp', /x/],
    ['Error', new Error('x')],
    ['TypedArray', runInNewContext('new Uint8Array([1])')],
    ['RegExp', runInNewContext('/x/')],
  ])('names %s', (name, value) => {
    const message = new RegExp(`a JavaScript ${name} has no YAML representation`);
    expect(() => safeDump(value)).toThrow(message);
    expect(() => safeDump({ nested: [value] })).toThrow(message);
    expect(() => safeDumpAll([value])).toThrow(message);
  });

  it('keeps dumping class instances', () => {
    class Point {
      x = 1;
    }
    expect(safeDump(new Point())).toBe('x: 1\n');
  });
});

describe('plain objects and instances without own keys', () => {
  const empty = (name: string) =>
    `cannot serialize to YAML: a JavaScript ${name} instance has no own enumerable properties`;

  it.each([
    ['Object.create(Object.prototype)', Object.create(Object.prototype)],
    ['a null-prototype object of another realm', runInNewContext('Object.create(null)')],
  ])('writes %s as an empty mapping', (_, value) => {
    expect(safeDump(value)).toBe('{}\n');
  });

  const nullPrototype = Object.assign(Object.create(null), { a: 1 });
  class Base {}

  it.each([
    ['an object over a null-prototype object with data', Object.create(nullPrototype), 'object'],
    ['an object over a literal', Object.create({ a: 1 }), 'object'],
    [
      'an object over a literal of another realm',
      runInNewContext('Object.create({a:1})'),
      'object',
    ],
    ['a class instance of another realm', runInNewContext('new (class Far {})()'), 'Far'],
    ['an instance of an anonymous class', new (class {})(), 'object'],
    ['an instance of a subclass', new (class Derived extends Base {})(), 'Derived'],
  ])('rejects %s', (_, value, name) => {
    expect(() => safeDump(value)).toThrow(empty(name));
  });

  it('writes only own keys while Object.prototype carries an enumerable one', () => {
    let output: string;
    // Writable, or the assertion library itself cannot assign its own properties.
    Object.defineProperty(Object.prototype, 'polluted', {
      value: 'yes',
      enumerable: true,
      writable: true,
      configurable: true,
    });
    try {
      output = safeDump({ a: 1, b: [{}] });
    } finally {
      Reflect.deleteProperty(Object.prototype, 'polluted');
    }
    expect(output).toBe('a: 1\nb:\n  - {}\n');
  });

  class Hidden {
    #x = 1;
    read(): number {
      return this.#x;
    }
  }

  it.each([
    ['a URL', new URL('http://a.b/'), 'URL'],
    ['a Date', new Date(0), 'Date'],
    ['a private-field instance', new Hidden(), 'Hidden'],
    ['a proxy of a private-field instance', new Proxy(new Hidden(), {}), 'Hidden'],
  ])('rejects a proxy around %s', (_, target, name) => {
    expect(() => safeDump(new Proxy(target, {}))).toThrow(empty(name));
    expect(() => safeDumpAll([{ v: new Proxy(target, {}) }])).toThrow(empty(name));
  });

  it.each([
    ['a literal', {}],
    ['a null-prototype object', Object.create(null)],
    ['a literal of another realm', runInNewContext('({})')],
  ])('writes a proxy around %s as an empty mapping', (_, target) => {
    expect(safeDump(new Proxy(target, {}))).toBe('{}\n');
  });

  it('writes the own fields of a proxied instance', () => {
    class Point {
      x = 1;
    }
    expect(safeDump(new Proxy(new Point(), {}))).toBe('x: 1\n');
  });

  it('lets an exception of a proxy trap reach the caller unchanged', () => {
    class TrapError extends Error {}
    const proxy = new Proxy(
      {},
      {
        ownKeys: () => {
          throw new TrapError('trap');
        },
      }
    );
    expect(() => safeDump(proxy)).toThrow(TrapError);
  });
});

describe('safeDumpAll budget', () => {
  it.each([5e7, 2 ** 32 - 1])('rejects a sparse array of length %d at once', (length) => {
    const documents: unknown[] = [];
    documents.length = length;
    expect(() => safeDumpAll(documents)).toThrow(/node count exceeds/);
  });

  it('dumps holes of a small array as null documents', () => {
    // biome-ignore lint/suspicious/noSparseArray: holes are the input under test
    expect(safeDumpAll([1, , 2])).toBe('1\n---\n~\n---\n2\n');
  });
});

describe('safeDumpAll output limit', () => {
  // Only a document at the 100 MiB cap tells the free root apart, which takes tens of seconds
  // on a debug build.
  it('accepts a single document of the largest size safeDump accepts', { timeout: 180_000 }, () => {
    const text = 'a'.repeat(100 * 1024 * 1024 - 1);
    expect(safeDumpAll([text])).toHaveLength(text.length + 1);
  });
});

describe('built-ins behind a user prototype', () => {
  class Bytes extends ArrayBuffer {}
  class Pattern extends RegExp {}
  class Members extends Set<number> {}
  class Point {
    x = 1;
  }

  function check(): void {
    expect(() => safeDump(new Bytes(1))).toThrow(/a JavaScript ArrayBuffer/);
    expect(() => safeDump(new Pattern('a'))).toThrow(/a JavaScript RegExp/);
    expect(() => safeDump(runInNewContext('new SharedArrayBuffer(1)'))).toThrow(
      /a JavaScript SharedArrayBuffer/
    );
    expect(safeDump(new Members([1]))).toBe(safeDump(new Set([1])));
    expect(safeDump(new Point())).toBe('x: 1\n');
  }

  it('are recognised by brand', check);

  it('are recognised where process.getBuiltinModule is missing (Node < 22.3)', () => {
    const original = process.getBuiltinModule;
    Reflect.set(process, 'getBuiltinModule', undefined);
    try {
      check();
    } finally {
      process.getBuiltinModule = original;
    }
  });
});

describe('user iterables', () => {
  class Countdown {
    private n = 3;
    next(): IteratorResult<number> {
      return this.n > 0 ? { done: false, value: this.n-- } : { done: true, value: undefined };
    }
    [Symbol.iterator](): this {
      return this;
    }
  }

  class Bag {
    size = 2;
    *[Symbol.iterator](): Generator<number> {
      yield 1;
      yield 2;
    }
  }

  it.each([
    ['a class that is its own iterator', () => new Countdown(), '- 3\n- 2\n- 1\n'],
    ['a class with a generator method', () => new Bag(), '- 1\n- 2\n'],
    [
      'a plain object with Symbol.iterator',
      () => ({ [Symbol.iterator]: () => [1].values() }),
      '- 1\n',
    ],
  ])('writes %s as a sequence', (_, make, yaml) => {
    expect(safeDump(make())).toBe(yaml);
  });

  it('keeps an object whose Symbol.iterator is not a function a mapping', () => {
    expect(safeDump({ a: 1, [Symbol.iterator]: 2 })).toBe('a: 1\n');
  });

  it('refuses a Symbol.iterator that returns a primitive', () => {
    expect(() => safeDump({ [Symbol.iterator]: () => 1 })).toThrow(/non-object/);
  });
});
