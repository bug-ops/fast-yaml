#!/bin/sh
# Installs the release wheel of one platform into each given interpreter, checks that pip picks
# the expected ABI and parses a document. POSIX sh: it also runs in Alpine and in Git Bash.
#
#   scripts/smoke-wheels.sh DIR PYTHON...   e.g. scripts/smoke-wheels.sh dist 3.12 3.15t
set -eu

if [ $# -lt 2 ]; then
  echo "usage: $0 DIR PYTHON..." >&2
  exit 2
fi
dist=$1
shift
work=smoke-work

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
