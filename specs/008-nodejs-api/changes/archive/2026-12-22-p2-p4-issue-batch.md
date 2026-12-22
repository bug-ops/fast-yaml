---
tags:
  - sdd
  - delta
created: 2026-12-22
status: merged
related:
  - "[[008-nodejs-api/spec]]"
---

# Delta: p2-p4-issue-batch (#893 #894 #896 #858 #898 #899 #901 #900 #871)

## ADDED

None.

## MODIFIED

### FR-008

- Old: | FR-008 | WHEN a value cannot be represented (function, `Buffer`, typed array, `DataView`, `ArrayBuffer`, `SharedArrayBuffer`, `RegExp`, `Error`, `WeakMap`, `WeakSet`, `WeakRef`, `Promise`, boxed `Symbol`, an async generator, iterator or other async iterable without `Symbol.iterator` (#824, #843), an invalid `Date`, a cycle through a mapping key or set member, depth over 256 without a cycle), THE SYSTEM SHALL throw rather than emit lossy YAML (`a JavaScript <kind> has no YAML representation`, recognized by built-in brand) (#798). | must |
- New: | FR-008 | WHEN a value cannot be represented (function, `Buffer`, typed array, `DataView`, `ArrayBuffer`, `SharedArrayBuffer`, `RegExp`, `Error`, `WeakMap`, `WeakSet`, `WeakRef`, `Promise`, boxed `Symbol`, an async generator, iterator or other async iterable without `Symbol.iterator` (#824, #843), an invalid `Date`, a cycle through a mapping key or set member, depth over 256 without a cycle), THE SYSTEM SHALL throw rather than emit lossy YAML (`a JavaScript <kind> has no YAML representation`, recognized by built-in brand, also with a `null` or replaced prototype, a `WeakRef` also across realms; the exception is an iterator or iterable that inherits `Symbol.iterator` or `Symbol.asyncIterator`, which loses that method under a `null` or `Object.prototype` prototype and is then read as a plain object, so without own keys it is written as `{}`; FR-032 gives the `Object.prototype` case) (#798, #858). | must |

### FR-017

- Old: | FR-017 | `safeDump*` SHALL dump a `BigInt` as a YAML integer (`5n` is `5`, `2n ** 70n` is `1180591620717411303424`), `-0` as `-0.0`, a `Set` as `!!set` with null members and a `Map` as a mapping; a `Set` or `Map` subclass SHALL be recognized by its built-in brand (also across realms), not by an overridden `Symbol.toStringTag`; an object that only claims the tag SHALL fail with `incompatible receiver`. Boxed `String`, `Number`, `Boolean` and `BigInt` SHALL dump as their primitive (#834). | must |
- New: | FR-017 | `safeDump*` SHALL dump a `BigInt` as a YAML integer (`5n` is `5`, `2n ** 70n` is `1180591620717411303424`), `-0` as `-0.0`, a `Set` as `!!set` with null members and a `Map` as a mapping; a `Set` or `Map` subclass SHALL be recognized by its built-in brand (also across realms), not by an overridden `Symbol.toStringTag`; an object that only claims the tag, a `Proxy` of a `Set` or `Map` included, SHALL fail with `cannot serialize to YAML: an object tagged <Set|Map> is not a <Set|Map> (incompatible receiver)` (#858). Boxed `String`, `Number`, `Boolean` and `BigInt` SHALL dump as their primitive (#834). | must |

### FR-030

- Old: | FR-030 | `safeDump*` SHALL write a `Date` (recognised by brand, also across realms) as its ISO 8601 string, charged to the dump budget; it loads back as a string. An invalid `Date` throws (#843). | must |
- New: | FR-030 | `safeDump*` SHALL write a `Date` (recognised by brand, also across realms and with a `null` or replaced prototype other than `Object.prototype`, #858) as its ISO 8601 string, charged to the dump budget; it loads back as a string. An invalid `Date` throws (#843). | must |

### FR-032 (own keys)

- Old: | FR-032 | `safeDump` and `safeDumpAll` SHALL write the own enumerable string keys of an object only, in `Object.keys` order, reading each member by its key value, so a key holding NUL keeps its member and is written with an escape, and a lone surrogate in a key is written as U+FFFD with its value, without an error, as `Map` keys, `Set` members and string values already are (#891, #896); two keys that become equal this way throw `two mapping keys are the same YAML key`. Each getter runs once and its exception reaches the caller unchanged. So inherited properties (a polluted `Object.prototype` included) are never written (#875). WHEN an object that is not plain has no such key THE SYSTEM SHALL throw `cannot serialize to YAML: a JavaScript <Name> instance has no own enumerable properties` instead of writing `{}` (#856); a `Proxy` answers with the prototype of its target. Plain means a `null` prototype or the `Object.prototype` of any realm. Arrays, iterables and the built-ins of FR-008, FR-017 and FR-030 keep their own rules. | must |
- New: | FR-032 | `safeDump` and `safeDumpAll` SHALL write the own enumerable string keys of an object only, in `Object.keys` order, reading each member by its key value, so a key holding NUL keeps its member and is written with an escape (#891). WHEN a key, `Map` key, `Set` member or string value holds a lone surrogate THE SYSTEM SHALL throw `cannot serialize to YAML: a string holds a lone surrogate U+XXXX at position N`, N being the UTF-16 index inside that string (#896). Each getter runs once and its exception reaches the caller unchanged. So inherited properties (a polluted `Object.prototype` included) are never written (#875). WHEN an object that is not plain has no such key THE SYSTEM SHALL throw `cannot serialize to YAML: a JavaScript <Name> instance has no own enumerable properties` instead of writing `{}` (#856); a `Proxy` answers with the prototype of its target. Plain means a `null` prototype or the `Object.prototype` of any realm. A built-in whose prototype is replaced by `Object.prototype` is read as a plain object: its own keys are written, and with none THE SYSTEM SHALL throw, except for a `WeakRef` or such an iterator or iterable (FR-008), written as `{}` (accepted deviation, #858). Arrays, iterables and the built-ins of FR-008, FR-017 and FR-030 keep their own rules. | must |

### Known deviation: hidden state

- Old: | Objects with hidden state on dump | A private-field-only instance throws (FR-032), as do cross-realm and proxied `WeakRef` and proxied `Date` (with the FR-032 message, not the one of a same-realm `WeakRef`). A `null`-prototype `Date` still writes `{}`, a proxied `Map` or `Set` throws a raw `TypeError`, and a `null`-prototype object forged to pass the realm test counts as plain | #856 closed; open, #858 |
- New: | Objects with hidden state on dump | A private-field-only instance throws (FR-032), as do cross-realm and proxied `WeakRef`, proxied `Date`, `Map` and `Set`. `null`-prototype `Date`, `Map` and `Set` keep their rules. A built-in re-prototyped to `Object.prototype` is read as a plain object (FR-032). A `null`-prototype object forged to pass the realm test counts as plain. On Node.js 22.0-22.2 boxed primitives, `WeakMap`, `WeakSet` and `Promise` are recognised only in the current realm with their own prototype | #856, #858 closed; accepted deviation |

### Known deviation: lone surrogates

- Old: | Lone surrogates in `safeDump*` | Written as U+FFFD without an error in keys, `Map` keys, `Set` members and string values; a NUL key round-trips (FR-032). | #891 closed; open, #896 |
- New: | Lone surrogates in input | `safeDump*` throws (FR-032, #896); `safeLoad` and other `String` inputs silently replace a lone surrogate with U+FFFD | #891, #896 closed; open, #920 |

## REMOVED

None.

## Deviations

- A built-in re-prototyped to `Object.prototype` is read as a plain object; a `WeakRef` with no own keys is then written as `{}`, because probing every `{}` for a `WeakRef` slows dumping (#858).
