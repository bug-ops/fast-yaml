# Security Policy

## Supported Versions

We release security updates for the following versions:

| Version | Supported          |
| ------- | ------------------ |
| 0.9.x   | :white_check_mark: |
| < 0.9   | :x:                |

**Note:** We only support the latest minor version. Please upgrade to receive security updates.

## Reporting a Vulnerability

We take security vulnerabilities seriously. If you discover a security issue, please follow responsible disclosure practices.

### Private Disclosure Process

**DO NOT** open a public GitHub issue for security vulnerabilities.

Instead, please report security issues privately:

1. **Email:** Send details to the project maintainers (contact via GitHub profile)
2. **GitHub Security Advisory:** Use [GitHub's private vulnerability reporting](https://github.com/bug-ops/fast-yaml/security/advisories/new)

### What to Include

Please provide as much information as possible:

- **Vulnerability Description**: What is the security issue?
- **Affected Components**: Which parts of the project are affected?
  - Rust crates (fast-yaml-core, fast-yaml-linter, etc.)
  - Python bindings
  - NodeJS bindings
- **Impact Assessment**: What can an attacker accomplish?
- **Reproduction Steps**: Detailed steps to reproduce the issue
- **Environment Details**:
  - Operating system
  - Rust version
  - Python/NodeJS version (if applicable)
  - fast-yaml version
- **Proof of Concept**: Code example demonstrating the issue (if available)
- **Suggested Fix**: Any ideas for remediation (optional)

### Example Report

```
Subject: [SECURITY] Buffer overflow in YAML parser

Description:
A buffer overflow vulnerability exists in the YAML parser when
processing malformed input with deeply nested structures.

Affected Component:
- fast-yaml-core v0.9.0
- All language bindings (Python, NodeJS)

Impact:
An attacker can cause a denial of service or potentially execute
arbitrary code by providing a crafted YAML file with 1000+ levels
of nesting.

Reproduction:
1. Create a YAML file with deeply nested mappings (see attached poc.yaml)
2. Parse the file using fast_yaml.safe_load()
3. Application crashes with segmentation fault

Environment:
- OS: Ubuntu 22.04
- Rust: 1.100.0
- fast-yaml: 0.9.0
- Python: 3.15

PoC: [Attached or link to private repository]
```

## Response Timeline

We aim to respond to security reports according to the following timeline:

| Stage | Timeline |
|-------|----------|
| **Initial Response** | Within 48 hours |
| **Vulnerability Assessment** | Within 7 days |
| **Fix Development** | Within 30 days (depending on severity) |
| **Security Patch Release** | As soon as fix is ready and tested |
| **Public Disclosure** | 90 days after patch release (coordinated) |

### Severity Levels

We classify vulnerabilities using the following severity levels:

**Critical:**
- Remote code execution
- Authentication bypass
- Data exfiltration

**High:**
- Denial of service
- Privilege escalation
- Memory corruption

**Medium:**
- Information disclosure
- Logic errors with security implications

**Low:**
- Minor information leaks
- Best practice violations

## Security Best Practices

### For Users

**Resource Limits (CLI):**
```bash
# Every limit has a safe default; tighten them for untrusted input
fy parse --max-input-bytes 10MiB --max-depth 64 --max-alias-bytes 1MiB --max-documents 1000 untrusted.yaml
```

| Limit | Flag | Default | Range |
|-------|------|---------|-------|
| Input size | `--max-input-bytes` | 100 MiB | 1 B to 1 GiB |
| Nesting depth | `--max-depth` | 256 | 1 to 512 |
| Alias expansion | `--max-alias-bytes` | 64 MiB | 1 B to 1 GiB |
| Documents per stream | `--max-documents` | 100000 | 1 to 10000000 |
| Parser scan-ahead | `--max-scan-ahead` | 4 MiB | 1 B to 1 GiB |
| Diagnostics per file (`fy lint`) | `--max-diagnostics` | 10000 | 1 or more |
| Lint units per file (`fy lint`) | `--max-lint-nodes` | 16 Mi | 1 or more |

A limit that is hit on a single input fails with an error and a hint naming the flag to raise (exit 1); in a `fy lint` batch the file is reported and the run exits 2. `--max-diagnostics` is the exception: it truncates the report, adds one `diagnostic-limit` summary and does not change the exit code. For `fy lint`, `max-input-bytes`, `max-scan-ahead` and `max-diagnostics` can also be set in the config file. A config file that `fy lint` discovers on its own can only lower `max-input-bytes`, `max-scan-ahead` and `max-diagnostics`; raising them takes `--config <FILE>` or the flag.

`fy convert yaml` also caps one JSON document at 4 Mi (4,194,304) values and keys, and at 256 MiB of YAML indentation implied by its nesting.

**Resource Limits (Python):**
```python
import fast_yaml

data = fast_yaml.safe_load(
    yaml_content,
    max_depth=64,
    max_alias_bytes=1024 * 1024,
    max_documents=1000,
)
```

**Resource Limits (Node.js):** `safeLoad`, `safeLoadAll`, `parseParallel`, `lint` / `Linter` and `processFiles` accept `maxDepth`, `maxAliasBytes`, `maxScanAhead` and `maxDocuments` (`formatFiles` ignores `maxAliasBytes`); `parseParallel`, `LintConfig` and `BatchConfig` also accept `maxInputBytes`.

**Untrusted Projects (`fy`):**

A `.fast-yaml.yaml` that `fy` discovers in a checked-out project is untrusted input. It can only lower the limits above, and a schema it names (`rules.schema.path`) must:

- be inside the config file's directory, after symlinks are followed, with every `$ref` inside the directory of the schema;
- use only patterns the linear-time regex engine supports (no look-around or backreferences), and together the patterns must compile to no more than an estimated 512 MiB (derived from the engine);
- have no `$dynamicRef` or `$recursiveRef`, and apply no more than 10,000 subschemas to one value (and 1,000,000 while the schema is checked).

`--config` and `--schema` are **trusted**: they can raise limits and name any schema file, and such a schema runs without the last two restrictions. Do not pass them a file from a source you do not trust. Schemas are never fetched over the network.

A discovered schema also has a budget. Each value is charged with the cost of the subschemas that can apply at its path (every combinator and `if` branch counts): subschema applications, plus the names in `required`, `dependentRequired` and `dependencies` (each `dependentRequired` entry and each list-valued `dependencies` entry costs one more, even with an empty list), plus the size of non-string `enum` and `const` values. Very long names and numbers written in the schema (property names, names in `required` and the dependency keywords, numeric bounds, `multipleOf`, and the keys and numbers of `const` and `enum`) count as further applications, one per 64 bytes. Each `patternProperties` pattern costs one more application for every mapping it applies to, even an empty one. Values that `unevaluatedProperties` and `unevaluatedItems` validate again are counted again. A file is refused with one `schema` error when:

- its documents together need more than 50,000,000 applications, counted before validation, and the check of actual reads described below does not accept it;
- it does not match the schema and needs more than 2,000,000 applications, because listing every violation keeps one error per failed application and takes time for each;
- it does not match the schema and listing its errors once needs more than 25,000,000 applications, where a failing `anyOf` or `oneOf` applies everything below it once more; or
- it does not match the schema and the errors of one document are estimated to retain more than 1 GiB, counting about 512 bytes per error plus the sizes of its values, their paths and the schema's strings.

The first three bounds count all documents of a file together; rescans by `unevaluated*` count against the first and third, not the second. The last one is per document, because errors are dropped once a document is reported.

That count assumes that every subschema reaches every value it can, which the validator does not do: it remembers what a `$ref` target matched and reads nothing below a schema that failed. So a file over the first bound, or over the 512 MiB budget below, is validated while its reads are counted. For each bound it is over, it gets the bound (less the cost of combining the member names of `allOf` branches) divided by the largest charge of one value in that bound's measure: 50,000,000 applications, or 512 MiB and at most 50,000,000 reads. A file over both gets the smaller number. A file found valid within its reads is accepted. A file found invalid is refused without listing its violations, and one that runs out is refused as over the bound that limited its reads. This check does not run if a path of the file could nest more than 256 schemas, because each nested schema takes stack, or if reading each value of the file once is already past 512 MiB.

The 1 GiB figure is an estimate, not a guarantee, and not an upper bound on resident memory. It assumes that every application fails, counts the error itself together with what it copies (strings and keys at the length JSON writes them), and leaves out the input and its parsed values. If a file is refused and you trust the schema, pass it with `--schema` or `--config` to get the full list.

A file that matches the schema is held only to the first bound and to the scan budget below.

Keywords that read a value have a second budget of 512 MiB per file: `pattern`, `patternProperties`, `format`, `contentEncoding`, `contentMediaType`, `minLength`, `maxLength`, `const`, `enum` and `uniqueItems`. For an integer too long for 64 bits it also covers the numeric keywords, which read its digits again each time: `type: integer`, `multipleOf`, `minimum`, `maximum`, `exclusiveMinimum`, `exclusiveMaximum`, `const` and `enum`. A lone `minLength` or `maxLength` is charged only for strings whose characters the validator has to count; the two in one subschema are charged for every string. Each byte or digit is counted once per check, or more for costlier checks (at least 64 times for a pattern with a Unicode word boundary `\b`), and again for each `unevaluated*` rescan. `format: regex` is charged for more than the length of the string: every named group and `\k` reference is also charged against every `(` and `\` in it, because the parser compares each group name with the others. A file that does not match the schema counts twice, because listing its violations reads the values again, and a failing `anyOf` or `oneOf` adds further reads: listing once is limited to 256 MiB. A file over this budget is refused with one `schema` error, unless the check of actual reads described above accepts it.

Looking up member names counts against the same 512 MiB. For each subschema with `properties` that applies to a mapping, each member costs one unit and one more for every 8 names in `properties`, plus a charge for comparing long names. Both file budgets also count the member names that `allOf` branches combine, once per file.

The charge for `unevaluated*` errs on the high side: a recursive schema that combines `anyOf` or `oneOf` with `unevaluatedProperties` can be refused at a moderate nesting depth.

**What is not bounded:**

- The time to compile the schema. The budget does not cover it, and a discovered schema can still make `fy` slow.
- The memory of the bounded backtracker that some patterns use. It is not bounded statically.

These limits reduce the denial-of-service surface of a discovered schema; they do not remove it. Treat a project you do not trust accordingly, for example by running `fy` under a time and memory limit.

- `fy lsp` applies the config discovered from its working directory, so the rules above apply to a project you open in an editor. The server reads each protocol message whole before it checks `max-input-bytes`, so it trusts the editor that starts it.
- `fy lint --fix` rewrites files in place. It refuses symlinks, and directory walks refuse hard links; a hard-linked file that you name explicitly is written through. It applies all safe fixes, whatever `--max-diagnostics` says.
- Python `base_dir` and Node.js `baseDir` confine `format_files_in_place` / `formatFilesInPlace` to one directory. The checks are stat-based: a concurrent directory swap or `chdir` is not stopped, and `hard_links="write"` writes through a hard link whose other names are outside the directory.

**Untrusted Input:**
- Always use `safe_load()` for untrusted YAML (not `load()`)
- Validate YAML structure against expected schema
- Keep the built-in limits on and tighten them (input size, depth, alias bytes, documents)
- Bound wall-clock time in the caller; the limits cap memory and stack, not CPU time
- Run in sandboxed environments for untrusted sources

### For Contributors

**Security Tooling:**

All contributors must run security checks before submitting PRs:

**Rust dependencies:**
```bash
# Check for known vulnerabilities
cargo audit

# Comprehensive dependency check
cargo deny check

# Check only security advisories
cargo deny check advisories

# Check license compliance
cargo deny check licenses
```

**NodeJS dependencies:**
```bash
cd nodejs

# Check for vulnerabilities
pnpm audit

# Fail on high/critical only
pnpm audit --audit-level=high
```

**Python dependencies:**
```bash
cd python

# Same check as CI
uv audit --frozen --preview-features audit-command
```

### Code Review Focus Areas

Security-critical code areas requiring extra scrutiny:

1. **FFI Boundaries:**
   - Python bindings (`python/src/`)
   - NodeJS bindings (`nodejs/src/`)
   - Memory safety across language boundaries

2. **Parser Logic:**
   - Input validation in `fast-yaml-core`
   - Resource limits (`fast_yaml_core::limits`) and recursion depth
   - Memory allocation patterns

3. **Parallel Processing:**
   - Thread safety in `fast-yaml-parallel`
   - Data race prevention
   - Resource cleanup

4. **Error Handling:**
   - Panic-free error propagation
   - No information leaks in error messages
   - Safe error recovery

## Security Features

### Current Protections

**Memory Safety:**
- Written in Rust with `unsafe_code = "deny"` (minimal unsafe limited to FFI boundaries)
- All unsafe code explicitly documented with SAFETY comments
- Core parsing and linting logic is 100% safe Rust
- No manual memory management in safe code
- Automatic bounds checking

**Input Validation:**
- YAML 1.2.2 spec compliance
- Safe schema support only (no arbitrary code execution)
- Configurable, always-on resource limits: input size, nesting depth, alias expansion, document count, parser scan-ahead
- Input that is not valid UTF-8, contains NUL, or is UTF-16/UTF-32 is rejected with an error
- File writes (`-i`, `-o`) are atomic, refuse read-only files, and `-o` refuses to overwrite an input file
- `fy` refuses a directory argument or glob base reached through a symlink (a file named explicitly inside a symlinked directory is still followed)
- Python `format_files_in_place` and Node.js `formatFilesInPlace` refuse hard links and symlinks unless allowed; symlinked parent directories are followed, so pass `base_dir` / `baseDir` for paths from an untrusted tree
- File names are escaped in terminal output so a hostile name cannot forge lines or move the cursor

**Dependency Security:**
- Automated dependency scanning with cargo-deny (Rust), `uv audit` (Python) and `pnpm audit` (Node.js)
- New dependency versions are not resolved until they are 7 days old (`.cargo/config.toml`)
- License compliance checks with cargo-deny
- Regular security updates

**Testing:**
- Fuzz targets for parse, format, lint, lint config, JSON conversion, parallel parsing, schema cost and a differential validator (`fuzz/`), run in CI
- Security test cases in test suite
- Coverage: ≥80% for critical paths

### Known Limitations

**Large File Handling:**
- Inputs above `--max-input-bytes` (default 100 MiB) are rejected; raising the limit raises memory use accordingly
- Parser memory is roughly 190x the `--max-scan-ahead` value per input; batch runs with many workers multiply that by the worker count
- Parallel processing is available for multi-document streams and file batches

**Lint Memory:**
- A lint is bounded per file by the input size, the lint-unit budget and the diagnostic cap. The worst peak measured with the defaults is 1.64 GiB for one file; batch runs can multiply it by the worker count
- On macOS the system allocator caches large freed blocks, which made a batch over several large files peak at about twice the memory of one file. `fy lint` therefore restarts itself once, with the same arguments, to run a batch with `MallocLargeCache=0`; a `MallocLargeCache` value already in the environment is kept. If the restart fails, the batch runs with the cache, and a later closed output pipe ends it by `SIGPIPE`
- `fy lint --fix` and `--diff` keep every fixable finding of a file in memory, whatever `--max-diagnostics` says; the input size and lint-unit limits bound them. In a batch, files too large for a worker's share of `--max-lint-nodes` are processed one at a time; smaller files can run alongside them
- Python and Node.js apply the same 10000-diagnostic and 16 Mi-unit defaults; only the diagnostic cap can be changed there

**Nested Structures and Aliases:**
- Nesting depth is capped (default 256, maximum 512; flow collections stop at 255)
- Alias expansion is budgeted per input (default 64 MiB); peak memory in parallel runs can reach workers x this budget
- Python and Node.js loaders share one object between an anchor and its aliases instead of copying it. Each alias is still charged its expanded size against the alias budget, so alias bombs are rejected
- Python and Node.js loaders, including `parse_parallel` / `parseParallel`, build cyclic structures for recursive aliases (`&a [*a]`). Code that walks untrusted data must guard against cycles; `JSON.stringify` throws on them
- A depth of 512 needs about 1 MiB of stack on the calling thread; do not run it on very small thread stacks

**CPU time:**
- There is no CPU-time limit; callers that parse hostile input should enforce a timeout

## Security Maintenance

### Dependency Updates

We monitor and update dependencies regularly:

- **Dependabot** enabled for automatic security updates
- Weekly dependency review
- Quarterly major version updates

### Vulnerability Scanning

Automated scanning in CI/CD pipeline:

`cargo deny check` runs in the `security` job of `.github/workflows/ci.yml` (actions are pinned to commit SHAs), and the fuzz targets run from `.github/workflows/fuzz.yml`.

### Security Audits

- Internal security reviews before major releases
- Community security audits welcome
- Professional security audit planned for v1.0

## Acknowledgments

We appreciate security researchers who responsibly disclose vulnerabilities:

- Security contributors will be credited in CHANGELOG.md
- Public acknowledgment after coordinated disclosure
- Recognition in security advisories

## Security Contact

For security concerns:

- **Private Reports:** Use GitHub Security Advisories or email maintainers
- **General Questions:** Open a GitHub Discussion
- **Public Issues:** Only for non-security bugs

## Additional Resources

- [OWASP YAML Security Cheat Sheet](https://cheatsheetseries.owasp.org/cheatsheets/YAML_Security_Cheat_Sheet.html)
- [Rust Security Guidelines](https://anssi-fr.github.io/rust-guide/)
- [YAML 1.2.2 Specification](https://yaml.org/spec/1.2.2/)

## License

This security policy is part of the fast-yaml project and is licensed under MIT and Apache-2.0.
