/**
 * Acceptance tests: `safeDump` refuses lone surrogates (#896) and recognises built-ins whose
 * prototype is `null`, replaced, foreign or proxied (#858).
 */

import { runInNewContext } from 'node:vm';
import { describe, expect, it } from 'vitest';
import { safeDump, safeDumpAll, safeLoad } from '../index';

const surrogate = (unit: string, position: number) =>
  `cannot serialize to YAML: a string holds a lone surrogate U+${unit} at position ${position}`;

describe('lone surrogates (#896)', () => {
  it.each([
    ['a high surrogate', '\ud800', 'D800', 0],
    ['a low surrogate', 'ab\udc00', 'DC00', 2],
    ['a reversed pair', '\udc00\ud800', 'DC00', 0],
    ['one after a pair', '\ud83d\ude00\udbff', 'DBFF', 2],
    ['one after NUL and U+FFFD', 'a\0\ufffd\udfff', 'DFFF', 3],
  ])('names %s by its UTF-16 position', (_, text, unit, position) => {
    expect(() => safeDump(text)).toThrow(surrogate(unit, position));
  });

  it.each([
    ['a value', () => ({ a: '\ud800' })],
    ['a sequence item', () => ['\ud800']],
    ['an object key', () => ({ '\ud800': 1 })],
    ['a nested object key', () => ({ o: [{ '\ud800': 1 }] })],
    ['a Map key', () => new Map([['\ud800', 1]])],
    ['a Map value', () => new Map([[1, '\ud800']])],
    ['a Set member', () => new Set(['\ud800'])],
    ['an iterator item', () => ['\ud800'].values()],
    ['a boxed String', () => new String('\ud800')],
  ])('refuses one in %s', (_, make) => {
    expect(() => safeDump(make())).toThrow(surrogate('D800', 0));
    expect(() => safeDump(make(), { sortKeys: true })).toThrow(surrogate('D800', 0));
    expect(() => safeDumpAll([make()])).toThrow(surrogate('D800', 0));
  });

  it('keeps U+FFFD and surrogate pairs', () => {
    const value = { '\ufffd': '\ud83d\ude00\ufffd', '\ud83d\ude00': ['\ufffd'] };
    expect(safeLoad(safeDump(value))).toEqual(value);
  });
});

const noForm = (name: string) => `a JavaScript ${name} has no YAML representation`;
const noKeys = (name: string) =>
  `cannot serialize to YAML: a JavaScript ${name} instance has no own enumerable properties`;

const reprototype = <T extends object>(value: T, prototype: object | null): T =>
  Object.setPrototypeOf(value, prototype) as T;

/** `WeakMap`, `WeakSet` and `Promise` have no brand probe without `node:util`. */
function checkHiddenBrands(withUtilTypes: boolean): void {
  const epoch = '"1970-01-01T00:00:00.001Z"\n';
  expect(safeDump(reprototype(new Date(1), null))).toBe(epoch);
  expect(safeDump({ d: reprototype(new Date(1), null) })).toBe(`d: ${epoch}`);
  expect(safeDump(reprototype(new Map([[1, 2]]), null))).toBe('1: 2\n');
  expect(safeDump(reprototype(new Set([1]), null))).toBe('!!set\n1: ~\n');

  const utilOnly: [string, () => object][] = [
    ['Promise', () => Promise.resolve()],
    ['WeakMap', () => new WeakMap()],
    ['WeakSet', () => new WeakSet()],
  ];
  const opaque: [string, () => object][] = [
    ...(withUtilTypes ? utilOnly : []),
    ['RegExp', () => /x/],
    ['ArrayBuffer', () => new ArrayBuffer(1)],
  ];
  for (const [name, make] of opaque) {
    expect(() => safeDump(reprototype(make(), null))).toThrow(noForm(name));
    expect(() => safeDump([reprototype(make(), Object.prototype)])).toThrow(noForm(name));
  }

  expect(() => safeDump(reprototype(new WeakRef({}), null))).toThrow(noForm('WeakRef'));
  expect(() => safeDump(reprototype(new Date(1), Object.prototype))).toThrow(noKeys('Date'));
  expect(() => safeDump(reprototype(new Set([1]), Object.prototype))).toThrow(noKeys('Set'));

  expect(() => safeDump(runInNewContext('new WeakRef({})'))).toThrow(noForm('WeakRef'));
  expect(() => safeDumpAll([runInNewContext('new WeakRef({})')])).toThrow(noForm('WeakRef'));
}

describe('built-ins behind a changed prototype (#858)', () => {
  it('are recognised by brand', () => checkHiddenBrands(true));

  it('are recognised where process.getBuiltinModule is missing (Node < 22.3)', () => {
    const original = process.getBuiltinModule;
    Reflect.set(process, 'getBuiltinModule', undefined);
    try {
      checkHiddenBrands(false);
    } finally {
      process.getBuiltinModule = original;
    }
  });

  it.each([
    ['a Map', 'Map', () => new Map([[1, 2]])],
    ['a Set', 'Set', () => new Set([1])],
    ['a Map of another realm', 'Map', () => runInNewContext('new Map([[1, 2]])') as object],
  ])('raises its own error for a proxy of %s', (_, kind, make) => {
    let caught: unknown;
    try {
      safeDump(new Proxy(make(), {}));
    } catch (error) {
      caught = error;
    }
    expect(caught).not.toBeInstanceOf(TypeError);
    expect((caught as Error).message).toBe(
      `cannot serialize to YAML: an object tagged ${kind} is not a ${kind} (incompatible receiver)`
    );
  });

  it('keeps null-prototype and look-alike objects mappings', () => {
    expect(safeDump(Object.create(null))).toBe('{}\n');
    expect(safeDump(Object.assign(Object.create(null), { a: 1 }))).toBe('a: 1\n');
    for (const prototype of [null, Object.prototype]) {
      const lookAlike = Object.create(prototype, {
        [Symbol.toStringTag]: { value: 'WeakRef' },
      }) as object;
      expect(safeDump(lookAlike)).toBe('{}\n');
    }
  });

  it('passes on the exception of a proxy trap unchanged', () => {
    const failure = new RangeError('from the trap');
    const proxy = new Proxy(Object.create(null) as object, {
      get: () => {
        throw failure;
      },
    });
    let caught: unknown;
    try {
      safeDump({ v: proxy });
    } catch (error) {
      caught = error;
    }
    expect(caught).toBe(failure);
  });
});
