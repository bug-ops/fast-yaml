#!/usr/bin/env bash
# Version gate of the release workflow: python/pyproject.toml, the Cargo workspace,
# nodejs/package.json and the release tag must name the same version before anything is published,
# and the uv pins and the uv image of the workflows must name the uv of the mise lock.
#
#   scripts/release-version.sh [REF]        check the tree in the current directory and print
#                                           `version=vX` and `version_no_v=X` for GITHUB_OUTPUT;
#                                           REF defaults to $GITHUB_REF
#   scripts/release-version.sh --self-test  check that the gate rejects known violations
set -euo pipefail

# Prints the value at the dotted key $2 of the TOML or JSON manifest $1
read_version() {
  python3 -c '
import json, sys, tomllib
with open(sys.argv[1], "rb") as manifest:
    value = (json if sys.argv[1].endswith(".json") else tomllib).load(manifest)
for key in sys.argv[2].split("."):
    value = value[key]
print(value)
' "$1" "$2"
}

# Fails unless each hand-written uv pin, and the uv image with its digest, appears exactly once and
# names the uv of the mise lock
check_uv_pins() {
  python3 -c '
import re, sys, tomllib

LOCK = ".config/mise/mise.lock"
RELEASE = ".github/workflows/release.yml"
BOOTSTRAP = ".github/workflows/yaml-test-suite-xfail-bootstrap.yml"
IMAGE = "ghcr.io/astral-sh/uv:"
# The uv image of any registry, by tag, digest or neither; setup-uv and URL paths are not images
ANY_IMAGE = r"[\w./-]*astral(?:-sh)?/uv(?![\w./-])[^\s\"\x27]*"

def read(path):
    with open(path, encoding="utf-8") as workflow:
        return workflow.read()

# Every spelling of the key counts, so an unquoted or repeated pin cannot pass unseen
def values(key, text):
    return re.findall(rf"^[^#\n]*?(?<![\w-]){key}[\"\x27]?[ \t]*:[ \t]*(.*?)[ \t]*$", text, re.M)

with open(LOCK, "rb") as lock:
    locked = [tool["version"] for tool in tomllib.load(lock)["tools"]["uv"]]
if len(locked) != 1:
    sys.exit(f"::error::{LOCK} must lock exactly one uv, found {locked}")

pins = {
    f"UV_VERSION of {RELEASE}": values("UV_VERSION", read(RELEASE)),
    f"version of the setup-uv step of {BOOTSTRAP}": [
        version
        for step in re.split(r"^(?= *- )", read(BOOTSTRAP), flags=re.M)
        if "astral-sh/setup-uv@" in step
        for version in values("version", step)
    ],
}
quoted = f"\"{locked[0]}\""
errors = [
    f"::error::{name} must pin the uv of {LOCK} as {quoted} exactly once, found {found}"
    for name, found in pins.items()
    if found != [quoted]
]
uncommented = re.sub(r"^[ \t]*#.*$", "", read(RELEASE), flags=re.M)
images = re.findall(ANY_IMAGE, uncommented)
expected = re.escape(f"{IMAGE}{locked[0]}-alpine@sha256:") + "[0-9a-f]{64}"
if len(images) != 1 or not re.fullmatch(expected, images[0]):
    errors.append(
        f"::error::{RELEASE} must name exactly one uv image, {IMAGE}{locked[0]}-alpine"
        f" with a sha256 digest, found {images}"
    )
sys.exit("\n".join(errors) or 0)
'
}

check() {
  local ref=$1 python_version workspace_version npm_version status=0
  python_version=$(read_version python/pyproject.toml project.version)
  workspace_version=$(read_version Cargo.toml workspace.package.version)
  npm_version=$(read_version nodejs/package.json version)

  if [[ "$workspace_version" != "$python_version" ]]; then
    echo "::error::Cargo.toml workspace version $workspace_version differs from python/pyproject.toml $python_version" >&2
    status=1
  fi
  if [[ "$npm_version" != "$python_version" ]]; then
    echo "::error::nodejs/package.json version $npm_version differs from python/pyproject.toml $python_version" >&2
    status=1
  fi
  # maturin respells a pre-release, so only X.Y.Z can match the wheel names
  if [[ "$ref" == refs/tags/v* ]] &&
    [[ "$ref" != "refs/tags/v$python_version" || ! "$python_version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    echo "::error::tag ${ref#refs/tags/} needs an X.Y.Z project.version in python/pyproject.toml equal to it, found $python_version" >&2
    status=1
  fi
  check_uv_pins || status=1
  ((status == 0)) || return "$status"

  echo "version=v$python_version"
  echo "version_no_v=$python_version"
}

# Writes manifests holding the versions $2 (Python), $3 (Cargo) and $4 (npm) into $1, and the uv pins
# $5 (mise lock), $6 (release workflow) and $7 (bootstrap workflow), each 0.1.0 unless given, and the
# uv image $8 of the release workflow, that of uv 0.1.0 unless given
fixture() {
  local digest
  digest=$(printf 'a%.0s' {1..64})
  mkdir -p "$1/python" "$1/nodejs" "$1/.config/mise" "$1/.github/workflows"
  printf '[[tools.uv]]\nversion = "%s"\n' "${5:-0.1.0}" >"$1/.config/mise/mise.lock"
  printf 'env:\n  UV_VERSION: "%s"\n  IMAGE: %s\n' "${6:-0.1.0}" \
    "${8-ghcr.io/astral-sh/uv:0.1.0-alpine@sha256:$digest}" >"$1/.github/workflows/release.yml"
  printf '      - uses: astral-sh/setup-uv@0\n        with:\n          version: "%s"\n' "${7:-0.1.0}" \
    >"$1/.github/workflows/yaml-test-suite-xfail-bootstrap.yml"
  printf '[project]\nversion = "%s"\n' "$2" >"$1/python/pyproject.toml"
  printf '[workspace.package]\nversion = "%s"\n' "$3" >"$1/Cargo.toml"
  printf '{"version": "%s", "scripts": {"version": "napi version"}}\n' "$4" >"$1/nodejs/package.json"
}

# expect pass|fail NAME REF PYTHON CARGO NPM [LOCK_UV RELEASE_UV BOOTSTRAP_UV IMAGE]
expect() {
  local want=$1 name=$2 ref=$3 dir
  shift 3
  dir=$(mktemp -d)
  fixture "$dir" "$@"
  verdict "$want" "$name" "$ref" "$dir"
}

# verdict pass|fail NAME REF DIR: runs the gate on DIR, then removes it
verdict() {
  local want=$1 name=$2 ref=$3 dir=$4 got=pass
  (cd "$dir" && check "$ref" >/dev/null 2>&1) || got=fail
  rm -rf "$dir"
  if [[ "$got" != "$want" ]]; then
    echo "self-test FAILED: $name (expected $want)" >&2
    return 1
  fi
  echo "self-test ok: $name ($want)"
}

self_test() {
  local rc=0 output dir image=ghcr.io/astral-sh/uv:0.1.0-alpine pinned other
  expect pass "tag equal to every manifest" refs/tags/v1.2.3 1.2.3 1.2.3 1.2.3 || rc=1
  expect pass "dry run of a branch" refs/heads/main 1.2.3 1.2.3 1.2.3 || rc=1
  expect pass "dry run of a pre-release" refs/pull/1/merge 1.2.3-rc.1 1.2.3-rc.1 1.2.3-rc.1 || rc=1
  expect fail "tag of another version" refs/tags/v1.2.4 1.2.3 1.2.3 1.2.3 || rc=1
  expect fail "pre-release tag" refs/tags/v1.2.3-rc.1 1.2.3-rc.1 1.2.3-rc.1 1.2.3-rc.1 || rc=1
  expect fail "Cargo workspace version behind" refs/tags/v1.2.3 1.2.3 1.2.2 1.2.3 || rc=1
  expect fail "npm version behind" refs/tags/v1.2.3 1.2.3 1.2.3 1.2.2 || rc=1
  expect fail "version mismatch in a dry run" refs/heads/main 1.2.3 1.2.2 1.2.3 || rc=1
  expect fail "mise lock on another uv" refs/heads/main 1.2.3 1.2.3 1.2.3 0.2.0 || rc=1
  expect fail "release workflow on another uv" refs/heads/main 1.2.3 1.2.3 1.2.3 0.1.0 0.2.0 || rc=1
  expect fail "bootstrap workflow on another uv" refs/heads/main 1.2.3 1.2.3 1.2.3 0.1.0 0.1.0 0.2.0 || rc=1

  pinned="$image@sha256:$(printf 'b%.0s' {1..64})"
  expect fail "uv image of another uv" refs/heads/main 1.2.3 1.2.3 1.2.3 0.1.0 0.1.0 0.1.0 "${pinned/0.1.0/0.2.0}" || rc=1
  expect fail "uv image without a digest" refs/heads/main 1.2.3 1.2.3 1.2.3 0.1.0 0.1.0 0.1.0 "$image" || rc=1
  expect fail "no uv image" refs/heads/main 1.2.3 1.2.3 1.2.3 0.1.0 0.1.0 0.1.0 alpine:3 || rc=1
  for other in "$pinned" "ghcr.io/astral-sh/uv@${pinned#*@}" docker.io/astral/uv:0.1.0-alpine astral/uv; do
    dir=$(mktemp -d)
    fixture "$dir" 1.2.3 1.2.3 1.2.3
    printf '  OTHER_IMAGE: %s\n' "$other" >>"$dir/.github/workflows/release.yml"
    verdict fail "second uv image ${other%%@*}" refs/heads/main "$dir" || rc=1
  done

  dir=$(mktemp -d)
  fixture "$dir" 1.2.3 1.2.3 1.2.3
  printf '      - uses: astral-sh/setup-uv@0\n        with:\n          version: 0.1.0\n' \
    >>"$dir/.github/workflows/yaml-test-suite-xfail-bootstrap.yml"
  verdict fail "second, unquoted bootstrap pin" refs/heads/main "$dir" || rc=1
  dir=$(mktemp -d)
  fixture "$dir" 1.2.3 1.2.3 1.2.3
  output=$(cd "$dir" && check refs/tags/v1.2.3)
  rm -rf "$dir"
  if [[ "$output" != $'version=v1.2.3\nversion_no_v=1.2.3' ]]; then
    echo "self-test FAILED: outputs (got: $output)" >&2
    rc=1
  else
    echo "self-test ok: outputs"
  fi
  return "$rc"
}

if [[ "${1:-}" == "--self-test" ]]; then
  self_test
else
  check "${1:-${GITHUB_REF:-}}"
fi
