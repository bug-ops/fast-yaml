/**
 * Acceptance tests: `safeDump` writes own properties only and rejects instances that would
 * lose their state (#875, #856).
 */

import { runInNewContext } from 'node:vm';
import { describe, expect, it } from 'vitest';
import { safeDump, safeDumpAll } from '../index';

const noOwnProperties = (name: string) =>
  `cannot serialize to YAML: a JavaScript ${name} instance has no own enumerable properties`;

class Private {
  #x = 1;
  read(): number {
    return this.#x;
  }
}

describe('own properties (#875)', () => {
  it('writes own properties and not inherited ones', () => {
    const value = Object.assign(Object.create({ inherited: 1 }), { own: 2 });
    expect(safeDump(value)).toBe('own: 2\n');
  });

  it('ignores a polluted Object.prototype', () => {
    let dumped: string[];
    // The assertions run after the key is gone: chai itself breaks on a polluted prototype.
    Object.defineProperty(Object.prototype, 'polluted', {
      value: 'yes',
      enumerable: true,
      configurable: true,
      writable: true,
    });
    try {
      dumped = [safeDump({ a: 1 }), safeDump([{ b: {} }])];
    } finally {
      Reflect.deleteProperty(Object.prototype, 'polluted');
    }
    expect(dumped).toEqual(['a: 1\n', '- b: {}\n']);
  });

  it.each([
    ['URL', () => new URL('http://a.b/')],
    ['AbortController', () => new AbortController()],
    ['TextEncoder', () => new TextEncoder()],
  ])('rejects a %s by its type name', (name, make) => {
    expect(() => safeDump({ v: make() })).toThrow(noOwnProperties(name));
  });
});

describe('instances without own properties (#856)', () => {
  it('rejects a class instance with private state', () => {
    expect(() => safeDump({ a: new Private() })).toThrow(noOwnProperties('Private'));
    expect(() => safeDumpAll([new Private()])).toThrow(noOwnProperties('Private'));
  });

  it('rejects Object.create(proto) without own keys', () => {
    expect(() => safeDump(Object.create({ a: 1 }))).toThrow(/has no own enumerable properties/);
  });

  // Guard: passes before the change.
  it.each([
    ['an object literal', () => ({})],
    ['a null-prototype object', () => Object.create(null)],
    ['an object literal of another realm', () => runInNewContext('({})') as object],
  ])('still writes %s as an empty mapping', (_, make) => {
    expect(safeDump(make())).toBe('{}\n');
  });

  // Guard: passes before the change.
  it('still writes the own fields of a class instance in Object.keys order', () => {
    class Point {
      z = 1;
      a = 2;
      10 = 3;
      2 = 4;
    }
    expect(safeDump(new Point())).toBe('"2": 4\n"10": 3\nz: 1\na: 2\n');
  });
});
