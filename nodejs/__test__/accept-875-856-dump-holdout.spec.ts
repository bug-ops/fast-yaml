/** Holdout acceptance tests for the `safeDump` property rule (#875, #856). */

import { describe, expect, it } from 'vitest';
import { safeDump } from '../index';

describe('safeDump property rule, holdout', () => {
  it('rejects an instance whose only own keys are symbols or non-enumerable', () => {
    class Hidden {
      [Symbol('s')] = 1;
      constructor() {
        Object.defineProperty(this, 'h', { value: 1, enumerable: false });
      }
    }
    expect(() => safeDump(new Hidden())).toThrow(
      /a JavaScript Hidden instance has no own enumerable properties/
    );
  });

  it('names the type without running user getters', () => {
    let ran = false;
    const proto = {
      get constructor() {
        ran = true;
        return Array;
      },
    };
    expect(() => safeDump(Object.create(proto))).toThrow(/has no own enumerable properties/);
    expect(ran).toBe(false);
  });

  it('does not visit inherited enumerable methods of a base object', () => {
    const value = Object.assign(Object.create({ method() {} }), { own: 1 });
    expect(safeDump(value)).toBe('own: 1\n');
  });
});
