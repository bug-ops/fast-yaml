#!/bin/sh
# Installs the release wheel of one platform into each given interpreter, checks that pip picks
# the expected ABI and parses a document. POSIX sh: it also runs in Alpine and in Git Bash.
#
#   scripts/smoke-wheels.sh DIR PYTHON...   e.g. scripts/smoke-wheels.sh dist 3.12 3.15t
#   scripts/smoke-wheels.sh --self-test     check that the script rejects known violations
set -eu

# Stands in for `uv venv`: the created interpreter fakes pip and the import, failing as STUB_* says
write_stubs() {
  cat >"$1/uv" <<'STUB'
#!/bin/sh
for venv; do :; done
mkdir -p "$venv/bin"
cp "$(dirname "$0")/python" "$venv/bin/python"
STUB
  cat >"$1/python" <<'STUB'
#!/bin/sh
if [ "$1" = -m ]; then
  [ -z "${STUB_INSTALL_FAILS:-}" ] || { echo "stub: install failed" >&2; exit 1; }
  while [ "$1" != --report ]; do shift; done
  printf '{"install":[{"download_info":{"url":"file:///dist/%s"}}]}' "$STUB_WHEEL" >"$2"
elif [ $# -eq 4 ]; then
  exec python3 "$@"
else
  [ -z "${STUB_IMPORT_FAILS:-}" ] || { echo "stub: import failed" >&2; exit 1; }
fi
STUB
  chmod +x "$1/uv" "$1/python"
}

# expect pass|fail NAME MESSAGE PYTHON WHEEL [STUB_VAR=1]: the script must also leave no file behind
expect() {
  want=$1 name=$2 message=$3 python=$4 wheel=$5 failure=${6:-STUB_NOTHING=1}
  case_dir=$root/case
  mkdir -p "$case_dir/cwd" "$case_dir/tmp"
  got=pass
  output=$(cd "$case_dir/cwd" &&
    env PATH="$root/bin:$PATH" TMPDIR="$case_dir/tmp" STUB_WHEEL="$wheel" "$failure" \
      sh "$script" dist "$python" 2>&1) || got=fail
  leftover=$(find "$case_dir/cwd" "$case_dir/tmp" -mindepth 1 -maxdepth 1)
  rm -rf "$case_dir"
  if [ "$got" = "$want" ] && [ -z "$leftover" ]; then
    case $output in
      *"$message"*)
        echo "self-test ok: $name ($want)"
        return 0
        ;;
    esac
  fi
  echo "self-test FAILED: $name (expected $want with '$message', got $got, left '$leftover')" >&2
  echo "$output" >&2
  return 1
}

self_test() {
  script=$(cd "$(dirname "$0")" && pwd)/$(basename "$0")
  root=$(mktemp -d "${TMPDIR:-/tmp}/smoke-wheels-test.XXXXXX")
  trap 'rm -rf "$root"' EXIT
  mkdir "$root/bin"
  write_stubs "$root/bin"
  abi3=fastyaml_rs-1.2.3-cp312-abi3-manylinux_2_17_x86_64.whl
  abi3t=fastyaml_rs-1.2.3-cp315-abi3.abi3t-manylinux_2_17_x86_64.whl
  rc=0
  expect pass "matching abi3 wheel" "installs and parses" 3.12 "$abi3" || rc=1
  expect pass "matching abi3t wheel" "installs and parses" 3.15t "$abi3t" || rc=1
  expect fail "wrong ABI" "expected a cp315-abi3.abi3t wheel" 3.15 "$abi3" || rc=1
  expect fail "install failure" "stub: install failed" 3.12 "$abi3" STUB_INSTALL_FAILS=1 || rc=1
  expect fail "import failure" "stub: import failed" 3.12 "$abi3" STUB_IMPORT_FAILS=1 || rc=1
  expect fail "unknown interpreter" "no expected wheel for Python 3.11" 3.11 "$abi3" || rc=1
  return "$rc"
}

if [ "${1:-}" = --self-test ]; then
  self_test
  exit
fi

if [ $# -lt 2 ]; then
  echo "usage: $0 DIR PYTHON..." >&2
  exit 2
fi
dist=$1
shift
work=$(mktemp -d "${TMPDIR:-/tmp}/smoke-wheels.XXXXXX")
trap 'rm -rf "$work"' EXIT

for python in "$@"; do
  # Each interpreter must pick its own wheel: cp312-abi3 also installs on 3.15 and would hide a broken abi3t wheel
  case $python in
    3.12 | 3.13 | 3.14) abi=cp312-abi3 ;;
    3.14t) abi=cp314-cp314t ;;
    3.15 | 3.15t) abi=cp315-abi3.abi3t ;;
    *)
      echo "::error::no expected wheel for Python $python"
      exit 1
      ;;
  esac
  venv=$work/$python
  uv venv --quiet --seed --managed-python --python "$python" "$venv"
  interpreter=$venv/bin/python
  [ -x "$interpreter" ] || interpreter=$venv/Scripts/python.exe
  "$interpreter" -m pip install --quiet --no-index --only-binary=:all: --find-links "$dist" \
    --report "$venv/report.json" fastyaml-rs
  wheel=$("$interpreter" -I -c 'import json, sys; print(json.load(open(sys.argv[1], encoding="utf-8"))["install"][0]["download_info"]["url"].rsplit("/", 1)[1])' "$venv/report.json" | tr -d '\r')
  case $wheel in
    fastyaml_rs-*-"$abi"-*.whl) ;;
    *)
      echo "::error::Python $python expected a $abi wheel, installed $wheel"
      exit 1
      ;;
  esac
  "$interpreter" -I -c "import fast_yaml; assert fast_yaml.safe_load('a: [1, 2]\nb: true\n') == {'a': [1, 2], 'b': True}"
  echo "Python $python: $wheel installs and parses"
done
