#!/usr/bin/env bash
# Completeness gate of the release workflow: a PyPI version cannot be uploaded twice, so nothing
# is published unless the distribution directory holds exactly one wheel per platform and ABI and
# the sdist, all of the released version.
#
# The expected list is written out here on purpose and not taken from the build matrix, so a wheel
# dropped from the build fails the release.
#
#   scripts/check-python-dist.sh DIR VERSION  check the distributions in DIR
#   scripts/check-python-dist.sh --self-test  check that the gate rejects known violations
set -euo pipefail
shopt -s nullglob

PLATFORMS=('manylinux*_x86_64' 'manylinux*_aarch64' musllinux_1_2_x86_64 musllinux_1_2_aarch64 'macosx_*_x86_64' 'macosx_*_arm64' win_amd64)
ABIS=(cp312-abi3 cp314-cp314t cp315-abi3.abi3t)

fail() {
  echo "::error::$1" >&2
  ls "$2" >&2
  return 1
}

check() {
  local dir=$1 version=$2 platform abi file matches total=0
  for platform in "${PLATFORMS[@]}"; do
    for abi in "${ABIS[@]}"; do
      # No cp314t wheel is built for Windows
      [[ "$platform" == win_amd64 && "$abi" == cp314-cp314t ]] && continue
      matches=0
      for file in "$dir"/*.whl; do
        # $platform stays unquoted so that == reads it as a pattern
        if [[ "$file" == "$dir/fastyaml_rs-${version}-${abi}-"$platform.whl ]]; then
          matches=$((matches + 1))
        fi
      done
      ((matches == 1)) || fail "expected one ${abi} wheel for ${platform} at version ${version}, found ${matches}" "$dir" || return 1
      total=$((total + 1))
    done
  done
  [[ -f "$dir/fastyaml_rs-${version}.tar.gz" ]] || fail "the sdist of version ${version} is missing" "$dir" || return 1
  local files=("$dir"/*)
  ((${#files[@]} == total + 1)) || fail "$dir holds ${#files[@]} files, expected $((total + 1))" "$dir" || return 1
  echo "Verified ${total} wheels and the sdist of version ${version}"
}

# A complete distribution set of version 1.2.3, spelled as maturin names the files
fixture() {
  local platform abi
  for platform in manylinux_2_17_x86_64.manylinux2014_x86_64 manylinux_2_17_aarch64.manylinux2014_aarch64 \
    musllinux_1_2_x86_64 musllinux_1_2_aarch64 macosx_10_12_x86_64 macosx_11_0_arm64 win_amd64; do
    for abi in cp312-abi3 cp314-cp314t cp315-abi3.abi3t; do
      [[ "$platform" == win_amd64 && "$abi" == cp314-cp314t ]] && continue
      : >"$1/fastyaml_rs-1.2.3-$abi-$platform.whl"
    done
  done
  : >"$1/fastyaml_rs-1.2.3.tar.gz"
}

# expect pass|fail NAME COMMAND..., where COMMAND mutates a complete set in the current directory
expect() {
  local want=$1 name=$2 dir got=pass
  shift 2
  dir=$(mktemp -d)
  fixture "$dir"
  (cd "$dir" && "$@")
  check "$dir" 1.2.3 >/dev/null 2>&1 || got=fail
  rm -rf "$dir"
  if [[ "$got" != "$want" ]]; then
    echo "self-test FAILED: $name (expected $want)" >&2
    return 1
  fi
  echo "self-test ok: $name ($want)"
}

self_test() {
  local rc=0 win=fastyaml_rs-1.2.3-cp312-abi3-win_amd64.whl
  expect pass "complete set" true || rc=1
  expect fail "missing wheel" rm "$win" || rc=1
  expect fail "missing abi3t wheel" rm fastyaml_rs-1.2.3-cp315-abi3.abi3t-musllinux_1_2_aarch64.whl || rc=1
  expect fail "missing sdist" rm fastyaml_rs-1.2.3.tar.gz || rc=1
  expect fail "sdist of another version" mv fastyaml_rs-1.2.3.tar.gz fastyaml_rs-1.2.2.tar.gz || rc=1
  expect fail "wheel of another version" mv "$win" "${win/1.2.3/1.2.2}" || rc=1
  expect fail "version-specific wheel instead of abi3" mv "$win" "${win/abi3/cp312}" || rc=1
  expect fail "second wheel for one platform" \
    cp fastyaml_rs-1.2.3-cp312-abi3-macosx_11_0_arm64.whl fastyaml_rs-1.2.3-cp312-abi3-macosx_12_0_arm64.whl || rc=1
  expect fail "unexpected file" cp "$win" fastyaml_rs-1.2.3-cp314-cp314t-win_amd64.whl || rc=1
  return "$rc"
}

if [[ "${1:-}" == "--self-test" ]]; then
  self_test
elif (($# == 2)); then
  check "$1" "$2"
else
  echo "usage: $0 DIR VERSION | --self-test" >&2
  exit 2
fi
