# fy

[![Crates.io](https://img.shields.io/crates/v/fast-yaml-cli)](https://crates.io/crates/fast-yaml-cli)
[![CI](https://img.shields.io/github/actions/workflow/status/bug-ops/fast-yaml/ci.yml?branch=main)](https://github.com/bug-ops/fast-yaml/actions)
[![License](https://img.shields.io/crates/l/fast-yaml-cli)](LICENSE)
[![MSRV](https://img.shields.io/badge/MSRV-1.100.0-blue)](https://blog.rust-lang.org/)

Fast YAML command-line processor: parse, format, lint, convert and serve diagnostics to editors. Built on [fast-yaml](https://github.com/bug-ops/fast-yaml) for high-performance YAML 1.2.2 processing.

## Installation

### From crates.io

```bash
cargo install fast-yaml-cli
```

> [!TIP]
> Use `cargo binstall fast-yaml-cli` for faster installation without compilation.

### From source

```bash
git clone https://github.com/bug-ops/fast-yaml
cd fast-yaml
cargo install --path crates/fast-yaml-cli
```

### Verify installation

```bash
fy --version
fy --help
```

## Usage

```bash
fy [OPTIONS] <COMMAND>
```

### Parse and validate

```bash
# Parse from file
fy parse config.yaml

# Parse from stdin
echo "name: test" | fy parse

# Show parse statistics
fy parse --stats large.yaml
```

A stream with no document (empty, only comments, only `...` or only a byte order mark) is valid, so `fy parse` succeeds, but `--stats` prints no statistics for it.

### Format YAML

**Single file:**

```bash
# Format to stdout
fy format messy.yaml

# Custom indentation (1-9 spaces)
fy format --indent 4 config.yaml

# Format in-place
fy format -i config.yaml
```

**Batch mode** (directories, globs, multiple files):

```bash
# Format entire directory (recursive)
fy format -i src/

# Format with glob pattern
fy format -i "configs/**/*.yaml"

# Multiple files
fy format -i file1.yaml file2.yaml file3.yaml

# Non-recursive directory formatting
fy format -i --no-recursive configs/

# Parallel processing with 8 workers
fy format -i -j 8 large-project/

# Read file paths from stdin
find . -name "*.yaml" | fy format -i --stdin-files

# Changed YAML files only (deleted and non-YAML entries are errors)
git diff --name-only --diff-filter=d -- '*.yaml' '*.yml' | fy format -i --stdin-files
```

#### Comments, blank lines and style

Formatting keeps comments and collapses each run of blank lines to one:

```bash
printf '# app\nname:    demo\n\n\n\nport: 8080 # http\n' | fy format
# # app
# name: demo
#
# port: 8080 # http
```

A comment that has no place in the output (for example, inside a collection used as a mapping key, as in `? [a, b] # note`) fails the file and nothing is written. `--strip-comments` drops all comments instead.

Put `# fy: format-ignore` above an entry to copy it verbatim:

```yaml
# fy: format-ignore
matrix: [ 1,   2 ]
```

`fy format` reads the `format:` section of `.fast-yaml.yaml` (or `--config <FILE>`; `--no-config` skips it):

```yaml
format:
  quote-style: single     # preserve (default), single or double
  blank-lines: preserve   # 0 removes them, 1 (default) keeps one per run, preserve keeps them all
```

`quote-style` changes only scalars that are already quoted. A discovered config that does not load fails `fy format`.

> [!TIP]
> Batch mode automatically detects when processing multiple files, directories, or glob patterns. Use `-j N` to control parallelism (default: auto-detect CPU cores).

**Include/exclude patterns:**

```bash
# Format all YAML except tests
fy format -i --exclude "**/tests/**" configs/

# Format only production configs
fy format -i --include "prod-*.yaml" configs/

# Combine patterns (respects .gitignore by default)
fy format -i --include "*.yaml" --exclude "draft-*" ./
```

**Dry run and output control:**

```bash
# Preview changes without modifying files
fy format -n configs/

# Quiet mode (only show errors)
fy format -i -q large-project/

# Verbose mode (show each file processed)
fy format -i -v configs/
```

### Convert formats

```bash
# YAML to JSON
fy convert json config.yaml > config.json

# JSON to YAML
fy convert yaml data.json > data.yaml

# Compact JSON (no pretty-print)
fy convert json --no-pretty app.yaml
```

### Lint YAML

```bash
# Lint with default rules
fy lint config.yaml

# Custom rules
fy lint --max-line-length 100 --indent-size 2 app.yaml

# JSON output for IDE integration
fy lint --format json config.yaml

# Changed YAML files only (deleted and non-YAML entries are errors)
git diff --name-only --diff-filter=d -- '*.yaml' '*.yml' | fy lint --stdin-files
# CI reports (files are named by absolute path)
fy lint --format github .      # GitHub Actions annotations
fy lint --format sarif . > results.sarif   # SARIF 2.1.0 for code scanning
fy lint --format parsable .    # path:line:col: [level] message (code)
```

Diagnostics can be suppressed inline with `# fy: disable [rules]`, `# fy: enable [rules]`, `# fy: disable-line [rules]` and `# fy: disable-file` (`# yamllint ...` is accepted too). `fy lint` reads `.fast-yaml.yaml` (or `--config <FILE>`, `--no-config` to skip) in yamllint style, including `extends`, per-rule severity and options, `ignore` and `yaml-files`.

**Presets:**

`extends` accepts `default`, `relaxed` (both as in yamllint), `kubernetes`, `github-actions`, `compose`, `gitlab-ci`, or the path of another config file. A preset name wins over a file of the same name; write `./compose` to name the file.

```yaml
extends: github-actions
```

| Preset | Difference from `default` |
|--------|---------------------------|
| `compose` | `document-start` off |
| `kubernetes` | `document-start` off, any sequence indentation, `.nan` and `.inf` are reported |
| `gitlab-ci` | `document-start` and `line-length` off |
| `github-actions` | as `gitlab-ci`, plus one space allowed inside `[ ]`, any sequence indentation, and `on:` keys are not reported by `truthy` |

`fy lint` shows at most 10,000 diagnostics per file, or N with `--max-diagnostics N` (or the `max-diagnostics` key of `.fast-yaml.yaml`), and then one `diagnostic-limit` summary whose severity is the highest of the omitted diagnostics. It limits output only: the exit code still follows every diagnostic, and the text footer counts the diagnostics shown.

`fy lint` also refuses a file that needs more than 16 Mi lint units (one per line and parser event, two per comment), which bounds memory; `--max-lint-nodes N` changes the budget:

```bash
fy lint --max-lint-nodes 1 config.yaml
# error: Failed to lint YAML
#   caused by[0] source needs more than 1 lint nodes (lines, parser events and comments)
#   hint: raise with --max-lint-nodes
```

**Autofix:**

`--fix` rewrites layout problems in place (spacing around `:`, `,`, braces and hyphens, comment spacing, blank lines, document markers, trailing whitespace, line endings and the final newline), then reports what is left. A fix is applied only when the data of every document stays the same.

```bash
printf 'name: demo   \nlist: [a,b]\n' > config.yaml

fy lint --diff config.yaml   # print the changes, write nothing, exit 1 if anything would change
fy lint --fix config.yaml    # apply them
cat config.yaml
# name: demo
# list: [a, b]
```

`--fix` needs files (use `--diff` for stdin), works on directories and globs, and refuses symlinks. It applies all safe fixes, whatever `--max-diagnostics` says, in at most 10 passes; if some remain it warns `safe fixes remain; run --fix again`.

On several files, `--fix` and `--diff` work in parallel; `-j N` sets the number of workers. Output order and exit code match `-j 1`. Files too large for a worker's share of `--max-lint-nodes`, and files reachable under several names in the run, are processed one at a time; other files can run alongside them.

**Validate against a JSON Schema:**

```bash
printf 'port: 99999\n' > config.yaml
printf '{"properties": {"port": {"maximum": 65535}}}\n' > schema.json

fy lint --format parsable --schema schema.json config.yaml
# .../config.yaml:1:7: [error] 99999 is greater than the maximum of 65535 (schema)
# exit code 2
```

Or name the schema in `.fast-yaml.yaml`, relative to the config file:

```yaml
rules:
  schema:
    path: schema.json
```

Every document of a stream is validated. A `$ref` may only name files in the directory of the schema; nothing is fetched over the network. A schema whose files declare one `$id` for different schemas or drafts does not load; identical copies under one draft do. A schema named by a config file that `fy` **discovers** on its own is restricted further, because a checked-out project controls it:

- it must be inside the directory of that config file, after symlinks are followed;
- `pattern`s run on a linear-time engine, so look-around and backreferences are refused;
- `$dynamicRef`, `$recursiveRef` and schemas that can apply too many subschemas to one value are refused;
- a schema whose patterns together compile to more than an estimated 512 MiB is refused when it is loaded;
- a file gets one `schema` error instead of being validated when it is over a budget:
  - more than 50,000,000 schema applications. Each value is counted with the cost of the subschemas that can apply at its path, and again when `unevaluatedProperties` or `unevaluatedItems` rescans it. Very long property names and numbers written in the schema count as further applications, and so do member names that `allOf` branches combine. A file over this count, or over the 512 MiB read budget below, is still accepted if it is valid and what the validator actually reads stays within every bound it is over; this is not tried if a path of the file could nest more than 256 schemas or if reading each of its values once is already past 512 MiB;
  - it does not match the schema and either needs more than 2,000,000 applications across its documents, needs more than 25,000,000 applications or 256 MiB of reads to list its errors once (a failing `anyOf` or `oneOf` applies everything below it once more), or has a document whose errors are estimated to retain more than 1 GiB (about 512 bytes per error plus what it copies). The violations are not listed. The 1 GiB is an estimate, not a cap on resident memory;
  - `pattern`, `format`, content, length, `const`, `enum` and `uniqueItems` checks, and the numeric keywords on integers past 64 bits (`type: integer`, `multipleOf`, `minimum`, `maximum` and their exclusive forms), would read more than 512 MiB in one file. Reads are weighted by their cost, `format: regex` is also charged by pairs of group names and groups, and an invalid file counts twice. Looking up each member name in `properties`, and the names that `allOf` branches combine, counts too.

  These budgets do not bound the time to compile the schema. `--schema` or `--config` removes them. See [SECURITY.md](../../SECURITY.md).

To use a schema without these restrictions, pass `--schema` or `--config`.

**Language server:**

`fy lsp` speaks the Language Server Protocol on stdin and stdout and publishes lint diagnostics when a document is opened or changed (full-text sync; diagnostics only). Point your editor's LSP client at the command `fy lsp` for YAML files. `file:` documents use the config file found from the server's working directory, so start it in the project root; other documents use the defaults.

`parsable` prints `info` and `hint` diagnostics as `warning`, like yamllint's two levels. Batch lint lists files in path order for every format, as do their failure lines on stderr, and are written file by file, so memory does not grow with the size of the report. In SARIF, `runs[0]` lists `results` before `tool`. Lines and columns (and the offsets of the `syntax` diagnostic) refer to the file text with a leading byte order mark removed (with [`--markdown`](#yaml-in-markdown), byte offsets count it). A file that cannot be parsed or read is reported as a `syntax` error, and the exit code and stderr message stay the same as with `--format text`. GitHub shows at most 10 annotations per level per step. The `github` format writes `file=` as an absolute path, which the runner maps relative to the workspace.

### YAML in Markdown

With `--markdown`, `fy lint` and `fy format` process the YAML inside `.md` and `.markdown` files (and stdin, read as Markdown) and leave the rest of the file alone:

```bash
printf -- '---\ntitle:   Hello\n---\n\n```yaml\na: 1\na: 2\n```\n' > page.md

fy lint --markdown --format parsable page.md
# .../page.md:2:9: [warning] too many spaces after colon (expected at most 1, found 3) (colons)
# .../page.md:7:1: [error] duplicate key 'a' (first defined at line 6) (duplicate-key)
# exit code 2

fy format --markdown -i page.md   # rewrites only the YAML blocks
```

- A block is front matter at the very start of the file, or a closed fence marked `yaml` or `yml`, indented with spaces only. Fences in blockquotes, unclosed fences and empty blocks are skipped.
- Lines and columns refer to the Markdown file. Byte offsets count the file as it is on disk, including a leading byte order mark (3 bytes), unlike for a plain YAML file. Each block is linted on its own, so `--max-diagnostics` counts per file and `# fy: disable-file` covers one block.
- `document-start`, `document-end` and `schema` do not run on blocks. `line-length` does not count the indent of the block.
- A YAML syntax error in a block is a `syntax` diagnostic (exit 2); the other blocks are still linted. The diagnostic of a block over a parser limit names the option that raises it. `fy format` fails the whole file and writes nothing.
- Directories also pick up `.md` and `.markdown`; `--include` replaces that selection.
- `--fix` and `--diff` cannot be combined with `--markdown`.

### Parser resource limits

`fy parse`, `fy convert` and `fy lint` accept `--max-depth` (1 to 512, default 256) and
`--max-alias-bytes` (1 to 1GiB, default 64MiB; suffixes `KiB`, `MiB`, `GiB`). Out-of-range values
are rejected. The alias budget is per file, so batch runs can use up to workers x `--max-alias-bytes` of
memory. For `fy convert`, the flags apply to YAML input only. `fy format` accepts `--max-depth`
and `--max-scan-ahead` (formatting never expands aliases); `--indent` is 1 to 9.

```bash
# Allow a large alias expansion
fy parse --max-alias-bytes 512MiB big.yaml

# Reject deeper nesting than 64 levels
fy lint --max-depth 64 config.yaml
```

### Scan-ahead limit

Every `fy` command accepts `--max-scan-ahead` (characters, 1 to 1GiB, default 4MiB; suffixes `KiB`, `MiB`,
`GiB`), which bounds how far the parser reads past the last node it reported and so bounds parser memory
(about 190 times the value per input). A flow collection that the parser reads whole (at the document root, in a `- ` entry,
nested in another flow collection, or after a tab), so any JSON document longer than the limit, minified or
pretty-printed, one scalar, or a run of comments longer than the limit is rejected with a hint to raise it;
block YAML, `key: [..]` and `--- [..]` are never affected. For `fy lint` the `max-scan-ahead` key of
`.fast-yaml.yaml` sets the limit when the flag is absent (see [Limits set in a config file](#limits-set-in-a-config-file)). `fy format` applies it to stdin, a single file and
batch runs.

```bash
fy parse --max-scan-ahead 64MiB big.json
```

### Input size limit

`fy parse`, `fy convert`, `fy format` and `fy lint` reject any input file, including each file of a
batch run, and stdin larger than `--max-input-bytes` (alias `--max-input-size`; 1 to 1GiB, default 100MiB; suffixes `KiB`,
`MiB`, `GiB`). For `fy lint` the `max-input-bytes` key of `.fast-yaml.yaml` sets the limit when the flag is absent.

```bash
fy parse --max-input-bytes 500MiB huge.yaml
```

### Limits set in a config file

A `.fast-yaml.yaml` that `fy lint` discovers on its own can lower `max-input-bytes`, `max-scan-ahead` and `max-diagnostics`, not raise
them above the defaults: the key is ignored with a warning. To raise a limit, name the file with `--config <FILE>`
or pass `--max-input-bytes` / `--max-scan-ahead` / `--max-diagnostics`.

### JSON size limit

`fy convert yaml` accepts at most 4 Mi (4,194,304) JSON values and keys in one document, and rejects a document whose
nesting would emit more than 256 MiB of indentation. Both limits are fixed and checked while the input is read; the
worst measured peak memory is under 1 GB.

## Commands

| Command | Description |
|---------|-------------|
| `parse` | Parse and validate YAML syntax |
| `format` | Format YAML with consistent style |
| `convert` | Convert between YAML and JSON |
| `lint` | Lint YAML with diagnostics, fixes and JSON Schema validation |
| `lsp` | Language server that publishes lint diagnostics |

## Options

### Common Options

| Option | Short | Description | Default |
|--------|-------|-------------|---------|
| `--no-color` | - | Disable colored output | - |
| `--quiet` | `-q` | Suppress non-error output | - |
| `--verbose` | `-v` | Enable verbose output (conflicts with `-q`) | - |
| `--max-input-bytes` | - | Input size limit (see above) | 100MiB |
| `--max-scan-ahead` | - | Parser scan-ahead limit (see above) | 4MiB |

### Write Options

`-o` and `-i` go after the subcommand that declares them; `fy -o out.yaml format` and `fy parse -o out.yaml` are usage errors (exit 2).

| Option | Short | Commands | Description | Default |
|--------|-------|----------|-------------|---------|
| `--output` | `-o` | `format`, `convert`, `lint` | Write to file | stdout |
| `--in-place` | `-i` | `format`, `convert` | Edit file in-place (conflicts with `-o`) | - |

`-i` and `-o` do not replace a read-only file (on Unix, one without the owner write bit): the command fails and the
file stays as it was. Make it writable first.

### Batch Mode Options

| Option | Short | Description | Default |
|--------|-------|-------------|---------|
| `--jobs` | `-j` | Number of parallel workers (0 = auto, 1-128) | auto-detect |
| `--stdin-files` | - | Read file paths from stdin; a missing path, directory, non-YAML file or line over 4096 bytes is an error | - |
| `--include` | - | Include pattern (glob, case-insensitive) | `*.yaml`, `*.yml` (`lint` also `.yamllint`) |
| `--exclude` | - | Exclude pattern (glob, case-insensitive) | none |
| `--no-recursive` | - | Disable recursive directory traversal | recursive |
| `--dry-run` | `-n` | Preview changes without modifying; exits 5 if any file would change | - |

> [!NOTE]
> Batch mode activates automatically when processing multiple paths, directories, glob patterns, or when using `--stdin-files`, `--include`, `--exclude`, or `--jobs`. Include and exclude patterns are case-insensitive. A run where every input is filtered out, or a directory holds no YAML files, exits with code 1; an empty `--stdin-files` list exits 0.

### Symlinked directories

A directory argument or the base directory of a glob that is reached through a symlink is refused. Below the current
directory, any symlink on the way counts; outside it, a symlink directly under `/` (such as `/tmp` on macOS) is
allowed. Pass the resolved path instead. A file that you name explicitly inside a symlinked directory is still
followed.

## Features

| Feature | Default | Description |
|---------|---------|-------------|
| `colors` | Yes | Colored terminal output |
| `linter` | Yes | The `lint` and `lsp` commands, JSON Schema validation and `.fast-yaml.yaml` |
| `arena` | Yes | Arena-backed parsing in `fast-yaml-core` |
| `all` | - | All features enabled |

Build with minimal features:

```bash
cargo build --release --no-default-features
```

> [!NOTE]
> The `linter` feature adds the `lint` and `lsp` commands. Without it, only `parse`, `format`, and `convert` are available, and `format` reads no config file.

## Debug Logging

`RUST_LOG` turns on debug events on stderr (stdout is unaffected): files skipped by discovery and why, the config file chosen, the worker count, pool building, scan-ahead retries and the sequential-vs-parallel choice. Without it nothing extra is printed.

```bash
RUST_LOG=debug fy lint --format json -j 4 configs/ 2> debug.log
RUST_LOG=fast_yaml_parallel=debug fy format -n configs/
```

## Exit Codes

| Code | Meaning |
|------|---------|
| 0 | Success |
| 1 | Run-time failure: invalid YAML, I/O, configuration, discovery or a size limit; for `fy format`, any file in a batch that failed; for `fy lint --diff`, something would change |
| 2 | Invalid arguments (a usage error from the argument parser), or `fy lint` found errors, or a lint batch (`--fix` included) had a file it could not read or parse |
| 5 | `fy format --dry-run`: at least one file would change (1 takes precedence if any file failed) |

Codes 3 and 4 are not used.

## Examples

### Pipeline usage

```bash
# Validate all YAML files
find . -name "*.yaml" -exec fy parse {} \;

# Format and convert in one pipeline
cat config.yaml | fy format | fy convert json > config.json

# Check YAML before committing
git diff --name-only --cached -- '*.yaml' | xargs -I {} fy lint {}
```

### CI/CD integration

```yaml
# GitHub Actions
- name: Validate YAML
  run: |
    cargo install fast-yaml-cli
    find . -name "*.yaml" -exec fy lint {} \;
```

## Performance

Built on `fast-yaml-core` for optimal performance:

- **Self-contained binary**: under 10 MB stripped (measured on macOS ARM64 with default features)
- **Batch processing**: Multi-threaded with automatic CPU detection
- **Streaming**: Memory-mapped I/O for files >512KB
- **Full YAML 1.2.2 compliance**

> [!TIP]
> Batch mode provides 3-6x speedup on multi-core systems when processing 100+ files. Use `-j N` to control worker count.

## License

Licensed under [MIT](../../LICENSE-MIT) or [Apache-2.0](../../LICENSE-APACHE) at your option.
