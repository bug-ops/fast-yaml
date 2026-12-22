#!/usr/bin/env bash
# Version gate of the release workflow: python/pyproject.toml, the Cargo workspace,
# nodejs/package.json and the release tag must name the same version before anything is published.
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
  ((status == 0)) || return "$status"

  echo "version=v$python_version"
  echo "version_no_v=$python_version"
}

# Writes manifests holding the versions $2 (Python), $3 (Cargo) and $4 (npm) into $1
fixture() {
  mkdir -p "$1/python" "$1/nodejs"
  printf '[project]\nversion = "%s"\n' "$2" >"$1/python/pyproject.toml"
  printf '[workspace.package]\nversion = "%s"\n' "$3" >"$1/Cargo.toml"
  printf '{"version": "%s", "scripts": {"version": "napi version"}}\n' "$4" >"$1/nodejs/package.json"
}

# expect pass|fail NAME REF PYTHON CARGO NPM
expect() {
  local want=$1 name=$2 ref=$3 dir got=pass
  shift 3
  dir=$(mktemp -d)
  fixture "$dir" "$@"
  (cd "$dir" && check "$ref" >/dev/null 2>&1) || got=fail
  rm -rf "$dir"
  if [[ "$got" != "$want" ]]; then
    echo "self-test FAILED: $name (expected $want)" >&2
    return 1
  fi
  echo "self-test ok: $name ($want)"
}

self_test() {
  local rc=0 output dir
  expect pass "tag equal to every manifest" refs/tags/v1.2.3 1.2.3 1.2.3 1.2.3 || rc=1
  expect pass "dry run of a branch" refs/heads/main 1.2.3 1.2.3 1.2.3 || rc=1
  expect pass "dry run of a pre-release" refs/pull/1/merge 1.2.3-rc.1 1.2.3-rc.1 1.2.3-rc.1 || rc=1
  expect fail "tag of another version" refs/tags/v1.2.4 1.2.3 1.2.3 1.2.3 || rc=1
  expect fail "pre-release tag" refs/tags/v1.2.3-rc.1 1.2.3-rc.1 1.2.3-rc.1 1.2.3-rc.1 || rc=1
  expect fail "Cargo workspace version behind" refs/tags/v1.2.3 1.2.3 1.2.2 1.2.3 || rc=1
  expect fail "npm version behind" refs/tags/v1.2.3 1.2.3 1.2.3 1.2.2 || rc=1
  expect fail "version mismatch in a dry run" refs/heads/main 1.2.3 1.2.2 1.2.3 || rc=1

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
