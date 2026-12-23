# fastyaml-rs

[![npm](https://img.shields.io/npm/v/fastyaml-rs)](https://www.npmjs.com/package/fastyaml-rs)
[![License](https://img.shields.io/badge/license-MIT%2FApache--2.0-blue)](../LICENSE-MIT)
[![Node.js](https://img.shields.io/badge/node-22+-green.svg)](https://nodejs.org/)

**High-performance YAML 1.2.2 parser for Node.js, powered by Rust.**

Drop-in replacement for js-yaml, **1.2-1.4x faster** in benchmarks, built on Rust's `saphyr-parser`. Full YAML 1.2.2 Core Schema compliance with TypeScript definitions included.

> **YAML 1.2.2 Compliance** — Unlike js-yaml (YAML 1.1 by default), `fastyaml-rs` follows the modern YAML 1.2.2 specification. This means `yes/no/on/off` are strings, not booleans, and octal numbers require `0o` prefix.

## Installation

```bash
# npm
npm install fastyaml-rs

# yarn
yarn add fastyaml-rs

# pnpm
pnpm add fastyaml-rs
```

**Requirements:** Node.js 22+. TypeScript definitions included.

## Quick Start

```typescript
import { safeLoad, safeDump } from 'fastyaml-rs';

// Parse YAML
const data = safeLoad(`
name: fast-yaml
version: 0.9.0
features:
  - fast
  - safe
  - yaml-1.2.2
`);

console.log(data);
// { name: 'fast-yaml', version: '0.9.0', features: ['fast', 'safe', 'yaml-1.2.2'] }

// Serialize to YAML
const yamlStr = safeDump(data);
console.log(yamlStr);
```

> **Migrating from js-yaml?** The API is compatible — just change your import! Dumping is `safeDump` / `safeDumpAll`; there is no `dump`.

## API Reference

### Parsing

```typescript
import { safeLoad, safeLoadAll } from 'fastyaml-rs';

// Parse single document
const doc = safeLoad('key: value');
// { key: 'value' }

// Parse multiple documents
const docs = safeLoadAll(`
---
first: 1
---
second: 2
`);
// [{ first: 1 }, { second: 2 }]
```

### Serialization

```typescript
import { safeDump, safeDumpAll } from 'fastyaml-rs';

// Dump single document
const yaml = safeDump({ name: 'test', count: 42 });
// 'name: test\ncount: 42\n'

// Dump with options
const sorted = safeDump(data, { sortKeys: true });

// Dump multiple documents
const multiDoc = safeDumpAll([{ a: 1 }, { b: 2 }]);
// '---\na: 1\n---\nb: 2\n'
```

### Options

```typescript
interface DumpOptions {
  sortKeys?: boolean; // Sort object keys alphabetically (default: false)
  indent?: number; // Indentation width 1-9 (default: 2)
  defaultFlowStyle?: boolean; // true writes flow style [...], {...}; null/false block (default)
  explicitStart?: boolean; // Add '---' document marker (default: false)
}
```

**Example with options:**

```typescript
const yaml = safeDump(data, {
  sortKeys: true,
  indent: 4,
  explicitStart: true,
});
```

### Aliases

For js-yaml compatibility, `load` and `loadAll` are provided as aliases of `safeLoad` and `safeLoadAll`. There is no `dump` alias: use `safeDump` and `safeDumpAll`.

```typescript
import { load, safeDump } from 'fastyaml-rs';

const data = load('key: value');
const yaml = safeDump(data);
```

### Linting

`lint()` honors inline suppression comments such as `# fy: disable-line duplicate-key`, `# fy: disable` / `# fy: enable` and `# fy: disable-file` (also spelled `# yamllint ...`); invalid directives are reported as `lint-directive` diagnostics. See the [directive reference](https://github.com/bug-ops/fast-yaml#inline-lint-directives).

## Batch Processing

Process multiple YAML files in parallel:

```typescript
import { processFiles, type BatchConfig } from 'fastyaml-rs';

// Parse multiple files
const result = processFiles([
  'config1.yaml',
  'config2.yaml',
  'config3.yaml',
]);
console.log(`Processed ${result.total} files, ${result.failed} failed`);

// With configuration
const config: BatchConfig = { workers: 4, indent: 2 };
const configured = processFiles(['config1.yaml'], config);
```

### Format Files

```typescript
import { formatFiles, formatFilesInPlace } from 'fastyaml-rs';

// Dry-run: get formatted content without writing
const results = formatFiles(['config.yaml']);
for (const result of results) {
  if (result.status === 'formatted') {
    console.log(`${result.path}: ${result.content.length} bytes`);
  } else {
    console.log(`${result.path}: ${result.error.kind} ${result.error.message}`);
  }
}

// In-place: format and write back
const written = formatFilesInPlace(['config.yaml']);
console.log(`Changed ${written.changed} files`);
```

Formatting keeps comments, collapses runs of blank lines to one and copies an entry below `# fy: format-ignore` verbatim.

`formatFilesInPlace` does not overwrite what it could damage. These files are listed in `errors` and left unchanged unless the third argument allows them (`comments` is also accepted by `formatFiles`):

| Option           | Default    | Other value | Applies to                                                        |
| ---------------- | ---------- | ----------- | ----------------------------------------------------------------- |
| `comments`       | `'keep'`   | `'strip'`   | Comments: kept (a comment with no place in the output fails the file) or dropped |
| `followSymlinks` | `false`    | `true`      | Paths that are symlinks; symlinked parent directories are followed |
| `hardLinks`      | `'refuse'` | `'write'`   | Files with several hard links (detected on Unix only)             |

Read-only files are always refused.

```typescript
import { formatFilesInPlace } from 'fastyaml-rs';

const stripped = formatFilesInPlace(['config.yaml'], undefined, { comments: 'strip' });
console.log(`Changed ${stripped.changed}, refused ${stripped.failed}`);
```

`baseDir` confines writing to one directory. A path with `..`, outside it or behind a symlinked directory below it fails; a followed symlink must resolve inside it. Use it for paths you did not choose yourself:

```typescript
import { formatFilesInPlace } from 'fastyaml-rs';

const confined = formatFilesInPlace(['project/a.yaml', 'other.yaml'], undefined, { baseDir: 'project' });
console.log(confined.errors[0]?.error.message);
// failed to read 'other.yaml': path is outside the base directory
```

The checks are stat-based, so a concurrent directory swap is not stopped, and `hardLinks: 'write'` rewrites a file that other names, possibly outside the directory, share.

### BatchConfig Options

```typescript
interface BatchConfig {
  workers?: number;           // Worker threads (omit = auto, 0 = sequential, max 128)
  maxInputBytes?: number;     // Max file size, 1..1073741824 (default: 100MiB)
  indent?: number;            // Indentation (default: 2)
  maxDepth?: number;          // Max nesting depth, 1..512 (default: 256); processFiles only
  maxAliasBytes?: number;     // Alias-expansion budget per file, 1..1073741824 (default: 64MiB); processFiles only
  maxScanAhead?: number;      // Characters the parser may read past the last node, 1..1073741824 (default: 4Mi)
  maxDocuments?: number;      // Max documents per file, 1..10000000 (default: 100000)
}
```

### BatchResult

```typescript
interface BatchResult {
  total: number;              // Total files processed
  success: number;            // Successfully processed
  changed: number;            // Files modified
  failed: number;             // Failed files
  durationMs: number;         // Processing time in ms
  errors: BatchError[];       // Error details
}

interface BatchError {
  path: string;
  error: FileError; // { kind: 'io' | 'decode' | 'parse' | 'limit' | 'format' | 'emptyDocument' | 'comments' | 'write' | 'threadPool', message: string }
}
```

## Linting

```typescript
import { lint, Linter, type LintConfig } from 'fastyaml-rs';

const config: LintConfig = {
  maxLineLength: 120,
  rules: {
    'line-length': { max: 100, severity: 'warning' },
    'document-start': { present: true },
    'quoted-strings': { 'quote-type': 'single', required: true },
    'key-ordering': 'disable',
    comments: 'info',
  },
  disabledRules: ['truthy'],
};

for (const d of lint('a: 1\n', config)) {
  console.log(`${d.span.start.line}:${d.span.start.column} ${d.code} ${d.message}`);
}
const linter = new Linter(config);
```

A lint reports at most 10,000 diagnostics, then one `diagnostic-limit` summary; set `maxDiagnostics` to change the cap. A source that needs more than 16 Mi lint units (one per line and parser event, two per comment) is rejected.

```typescript
import { lint } from 'fastyaml-rs';

for (const d of lint('a: 1\na: 2\na: 3\na: 4\n', { maxDiagnostics: 2 })) {
  console.log(d.code, d.message);
}
// duplicate-key duplicate key 'a' (first defined at line 1)
// duplicate-key duplicate key 'a' (first defined at line 1)
// diagnostic-limit output truncated: 1 more diagnostic not shown (1 error); limit is 2 per file
```

### Aliases and cycles

An anchor and its aliases load as one shared object, and a recursive alias loads as a cycle. `JSON.stringify` throws on a cyclic result. Cyclic data is dumped with anchors and aliases, so it round-trips:

```typescript
import { safeDump, safeLoad } from 'fastyaml-rs';

const list: unknown[] = [1];
list.push(list);
const text = safeDump(list); // '&anchor1\n- 1\n- *anchor1\n'

const loaded = safeLoad(text) as unknown[];
loaded[1] === loaded; // true

const [a, b] = safeLoad('[&p {x: 1}, *p]') as object[];
a === b; // true
```

Copy a shared object before changing it if the change must not show up under its other aliases. A recursive alias used as a `<<` merge value is an error.

`rules` is the same mapping as `rules:` in the `fy lint --config` file, so option keys are
kebab-case. An entry is a severity (`error`, `warning`, `info`, `hint`, any case), `'enable'`,
`'disable'`, or an object with `enabled`, `severity` and the rule's options (see the option table
in the `fast-yaml-linter` README). Unknown rules, unknown options, wrong types and `null` values
(except `line-length.max`, where `null` removes the limit) throw an `Error` naming the rule and
option.

Fields are applied in order: the `rules` patch, then `maxLineLength`, `indentSize`,
`requireDocumentStart`, `requireDocumentEnd`, `allowDuplicateKeys` (the last three only when `true`), then `disabledRules`, which
wins; so `indentSize: 2` beats `rules.indentation.spaces: 4`. Unset `maxLineLength` keeps the rule default; `0` and an `indentSize` outside 1 to 255
throw. `requireDocument*: false` leaves the rule unchanged.

## Parse Limits

`safeLoad`, `safeLoadAll`, `load`, `loadAll`, `parseParallel`, `lint` / `Linter`, and `processFiles` accept two limits (as options, `ParallelConfig`, `LintConfig`, or `BatchConfig`):

```javascript
import { safeLoad } from 'fastyaml-rs';

safeLoad(deepYaml, { maxDepth: 400 });            // default 256, range 1..512
safeLoad(aliasHeavyYaml, { maxAliasBytes: 2 ** 28 }); // default 64MiB, range 1..1GiB
safeLoad(bigRootFlowJson, { maxScanAhead: 2 ** 26 }); // default 4Mi characters, range 1..1Gi
```

- Flow collections (`[]`, `{}`) stop at 255 levels whatever `maxDepth` is; deeper flow nesting throws `flow collection nesting exceeds the scanner limit of 255 levels`.
- Values must be integers within the range; `0`, negatives, fractions, `NaN`, and out-of-range values throw `maxDepth must be between 1 and 512, got N`.
- `maxAliasBytes` is an estimate of alias-expansion cost per call (per file in batch runs); JavaScript objects cost several times the estimate, so keep it modest on memory-constrained hosts.
- `maxScanAhead` bounds how far the parser reads past the last node it reported, which bounds parser memory (about 190x the value). A flow collection that the parser reads whole (at the document root, in a `- ` entry, nested in another flow collection, or after a tab), so any JSON document longer than the limit, minified or pretty-printed, a single scalar, or a run of comments longer than the limit throws `parser lookahead exceeds N characters past the last node`; raise `maxScanAhead` for such input. Block YAML, `key: [..]` and `--- [..]` are not affected. It applies to `safeLoad`, `safeLoadAll`, `parseParallel`, `lint`, `processFiles` and `formatFiles`.
- `safeLoad`, `safeLoadAll`, `parseParallel` / `parseParallelAsync`, `lint`, `processFiles` and `formatFiles` accept `maxDocuments` (integer, 1..10000000, default 100000; a longer stream throws `document count exceeds N`); `parseParallel` / `parseParallelAsync` also accept `maxInputBytes`; `processFiles` accepts `maxInputBytes`; all throw the same `... must be between 1 and N, got V` error for invalid values.
- `lint` / `Linter` also accept `maxInputBytes` (integer, 1..1073741824, default 100MiB) and reject larger sources. It bounds linting work on oversized input; the source is already in memory when checked, so it is not a memory bound.
- The calling thread needs about 1 MiB of stack at depth 512 (roughly 980 KiB measured in release); on stacks of 512 KiB or less (for example a worker with `stackSizeMb: 0.5`) the process can abort and the overflow cannot be caught, while the default 256 is safe. `formatFiles` / `formatFilesInPlace` apply `maxDepth` and `maxScanAhead` and ignore `maxAliasBytes`; `indent` (1..9) throws when out of range instead of being clamped.

## YAML 1.2.2 Differences

`fastyaml-rs` implements **YAML 1.2.2 Core Schema**, which differs from js-yaml's default YAML 1.1:

| Feature        | js-yaml (YAML 1.1) | fastyaml-rs (YAML 1.2.2) |
| -------------- | ------------------ | ------------------------ |
| `yes/no`       | `true/false`       | `"yes"/"no"` (strings)   |
| `on/off`       | `true/false`       | `"on"/"off"` (strings)   |
| `014` (octal)  | `12`               | `14` (decimal)           |
| `0o14` (octal) | Error              | `12`                     |

### Examples

```typescript
import { safeLoad } from 'fastyaml-rs';

// Booleans — only true/false
safeLoad('true'); // true
safeLoad('false'); // false
safeLoad('yes'); // "yes" (string!)
safeLoad('no'); // "no" (string!)

// Octal numbers — require 0o prefix
safeLoad('0o14'); // 12 (octal)
safeLoad('014'); // 14 (decimal, NOT octal!)

// Special floats
safeLoad('.inf'); // Infinity
safeLoad('-.inf'); // -Infinity
safeLoad('.nan'); // NaN

// Null values
safeLoad('~'); // null
safeLoad('null'); // null
```

## Supported Types

| YAML Type              | JavaScript Type |
| ---------------------- | --------------- |
| `null`, `~`            | `null`          |
| `true`, `false`        | `boolean`       |
| `123`, `0x1F`, `0o17`  | `number`        |
| `1.23`, `.inf`, `.nan` | `number`        |
| `"string"`, `'string'` | `string`        |
| `[a, b, c]`            | `Array`         |
| `{a: 1, b: 2}`         | `Object`        |
| `!!set {a, b}`         | `{a: null, b: null}` (js-yaml form) |

`safeDump` throws for binary data (`Buffer`, typed arrays, `DataView`, `ArrayBuffer`, `SharedArrayBuffer`), `RegExp` and `Error` objects, which have no YAML representation. `WeakMap`, `WeakSet`, `WeakRef`, `Promise`, boxed symbols, async iterators and other async iterables (an object with `Symbol.asyncIterator` but no `Symbol.iterator`) throw too. So does an object tagged `Set` or `Map` that is not one, such as a `Proxy` of a `Map`: `cannot serialize to YAML: an object tagged Map is not a Map (incompatible receiver)`.

A string or object key with a lone surrogate has no UTF-8 form, so `safeDump` and `safeDumpAll` throw instead of writing U+FFFD. The position is the UTF-16 index inside that string:

```typescript
import { safeDump } from 'fastyaml-rs';

try {
  safeDump({ name: 'ab\ud800' });
} catch (error) {
  console.log(String(error));
}
// Error: cannot serialize to YAML: a string holds a lone surrogate U+D800 at position 2
```

String inputs are checked the same way: YAML text, lint source, file path and rule config, batch paths and `baseDir`, and the `Mark` name. A lone surrogate fails with code `InvalidArg` and the message `<name> holds a lone surrogate U+XXXX at position N`, where `<name>` identifies the input and `N` is the UTF-16 index inside that string:

```typescript
import { safeLoad } from 'fastyaml-rs';

try {
  safeLoad('a: \ud800');
} catch (error) {
  console.log((error as { code?: string }).code, String(error));
}
// InvalidArg Error: yamlStr holds a lone surrogate U+D800 at position 3
```

`parseParallelAsync` rejects its promise. Batch functions reject the whole call before they touch any file.

A `Date` is written as its ISO 8601 string, which loads back as a string, not a `Date`. An invalid `Date` throws:

```typescript
import { safeDump, safeLoad } from 'fastyaml-rs';

safeLoad(safeDump(new Date(0))); // '1970-01-01T00:00:00.000Z'
```

Any other iterable (a generator, `map.values()`, `URLSearchParams`, an object with `Symbol.iterator`) is consumed and written as a sequence; `Set`, `Map` and binary data keep the rules above. Boxed primitives are written as their values:

```typescript
import { safeDump } from 'fastyaml-rs';

safeDump({ ids: [1, 2].values(), name: new String('ab') });
// 'ids:\n  - 1\n  - 2\nname: ab\n'
```

Objects are written with their own enumerable string keys only, in `Object.keys` order, so inherited properties and symbol keys are left out. An object that is not plain (its prototype is neither `null` nor the `Object.prototype` of some realm) and has no such key throws instead of being written as `{}`. This covers a `URL` and a class instance that has only private fields:

```typescript
import { safeDump } from 'fastyaml-rs';

for (const value of [Object.create({ inherited: 1 }), new URL('https://example.com')]) {
  try {
    safeDump(value);
  } catch (error) {
    console.log(String(error));
  }
}
// Error: cannot serialize to YAML: a JavaScript object instance has no own enumerable properties
// Error: cannot serialize to YAML: a JavaScript URL instance has no own enumerable properties
```

Built-ins keep their rules when their prototype is `null` or replaced: such a `Date` is still written as its ISO 8601 string, and a `WeakRef`, from any realm, still throws. Other iterators and iterables that inherit `Symbol.iterator` or `Symbol.asyncIterator` are the exception: they lose that method with their prototype and are then written like any other object, so with no own key they become `{}` under `null` or `Object.prototype`.

A built-in whose prototype is set to `Object.prototype` is read as a plain object instead. Its own enumerable string keys are written, so a `Map` loses its entries and a `Buffer` is written as a mapping of its indices. With no such key, `safeDump` throws, except that a `WeakRef` or such an iterator or iterable is written as `{}`. Arrays, functions and `Error` objects keep their rules even then. `Object.prototype` here is the one from the realm that loaded `fastyaml-rs`; another realm's counts as any other replacement.

On Node.js 22.0 to 22.2, boxed primitives, `WeakMap`, `WeakSet` and `Promise` are recognised only when they come from the current realm (not from a `node:vm` context) and keep their prototype.

A stream with no document (empty, whitespace, only a byte order mark, only comments or only `...`) makes `safeLoadAll`, `loadAll`, `parseParallel` and `parseParallelAsync` return `[]`, and `safeLoad` and `load` return `null`. A lone `---` is one `null` document.

Floats are written with a dot and a signed exponent so YAML 1.1 readers such as PyYAML read them as floats (`1e300` becomes `1.0e+300`). `safeDump` writes a JavaScript `Set` as a `!!set` and a `Map` as a mapping, so the round trip
through `safeLoad` is one-way (a `!!set` loads as an object). Two `Set` members or `Map` keys that
are the same YAML value (`null` and `undefined`) are an error. `safeLoad` rejects, with the
position, a `!!set` member that has a value, a repeated `<<` key in one mapping, and keys that
differ in YAML but share a property name (`1` and `"1"`).

A float mapping key becomes the property name `String(number)` would give (`1e21` is `"1e+21"`, `.inf` is `"Infinity"`, `-0.0` is `"0"`), as in js-yaml, and collision errors spell it the same way.

Integers beyond the `i64` range load as decimal strings, not `BigInt`, so `safeLoad` never loses digits; `safeDump` writes a JavaScript `BigInt` as a YAML integer, so `safeDump(2n ** 70n)` gives `1180591620717411303424` and loads back as that string. `-0` dumps as `-0.0` and loads back as `-0`.

## Security

Input validation is enforced to prevent denial-of-service attacks:

| Limit                 | Default         | Option                       |
| --------------------- | --------------- | ---------------------------- |
| Max input size        | 100 MiB         | `maxInputBytes`              |
| Max documents         | 100,000         | `maxDocuments`               |
| Max nesting depth     | 256 (1..512)    | `maxDepth`                   |
| Max alias expansion   | 64 MiB          | `maxAliasBytes`              |
| Max parser scan-ahead | 4 Mi characters | `maxScanAhead`               |
| Max worker threads    | 128             | `workers` / `threadCount`    |

## Performance

Measured against js-yaml 4.1.1 (Apple M3 Pro, process start included):

| File Size     | Parse speedup | Dump speedup |
| ------------- | ------------- | ------------ |
| Small (502B)  | **1.15x**     | **1.22x**    |
| Medium (44KB) | **1.22x**     | **1.29x**    |
| Large (449KB) | **1.20x**     | **1.42x**    |

Run benchmarks yourself:

```bash
npm run bench
```

## Platform Support

Pre-built binaries are available for:

| Platform      | Architecture |
| ------------- | ------------ |
| Linux (glibc) | x64, ARM64   |
| Linux (musl)  | x64          |
| macOS         | x64, ARM64   |
| Windows       | x64, ARM64   |

npm refuses to install the package on other operating systems or CPU architectures. On an unsupported combination that npm still accepts (such as ARM64 musl), loading the package throws an error that names your platform and the supported ones.

## Development

### Prerequisites

- Node.js >= 22
- Rust >= 1.100.0
- NAPI-RS CLI (`npm install -g @napi-rs/cli`)

### Build from Source

```bash
# Clone repository
git clone https://github.com/bug-ops/fast-yaml.git
cd fast-yaml/nodejs

# Install dependencies
npm install

# Build debug version
npm run build:debug

# Build release version
npm run build

# Run tests
npm test

# Run benchmarks
npm run bench
```

### Scripts

| Script                | Description                  |
| --------------------- | ---------------------------- |
| `npm run build`       | Build release native module  |
| `npm run build:debug` | Build debug native module    |
| `npm test`            | Run test suite               |
| `npm run bench`       | Run benchmarks               |
| `npm run format`      | Format code with Biome       |
| `npm run lint`        | Lint code with Biome         |
| `npm run check`       | Format and lint with Biome   |
| `npm run typecheck`   | Run TypeScript type checking |

## Technology Stack

- **YAML Parser**: [saphyr-parser](https://github.com/saphyr-rs/saphyr) — Rust YAML 1.2.2 parser
- **Node.js Bindings**: [NAPI-RS](https://napi.rs/) — Zero-cost Node.js bindings
- **Test Framework**: [Vitest](https://vitest.dev/) — Fast test runner
- **Linter/Formatter**: [Biome](https://biomejs.dev/) — Fast all-in-one toolchain

## Related Packages

- [fastyaml-rs (Python)](https://pypi.org/project/fastyaml-rs/) — Python bindings for the same Rust core

## License

Licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](../LICENSE-APACHE))
- MIT license ([LICENSE-MIT](../LICENSE-MIT))

at your option.
