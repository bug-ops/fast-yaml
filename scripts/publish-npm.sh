#!/usr/bin/env bash
# npm step of the release workflow: publishes the checked tarball unless its version is already on
# npm, so a repeated run of a tag can finish the release.
#
#   scripts/publish-npm.sh DIR        publish the one tarball in DIR
#   scripts/publish-npm.sh --self-test  check the skip and failure paths against stub curl and npm
set -euo pipefail
shopt -s nullglob

publish() {
  local tarballs=("$1"/*.tgz) tarball manifest name version status published checked
  if ((${#tarballs[@]} != 1)); then
    echo "::error::expected one tarball in $1, found ${#tarballs[@]}" >&2
    return 1
  fi
  # A bare dir/file.tgz reads to npm as a GitHub repository
  tarball=$(cd "$1" && pwd)/${tarballs[0]##*/}
  manifest=$(tar -xOzf "$tarball" package/package.json)
  name=$(jq -er .name <<<"$manifest")
  version=$(jq -er .version <<<"$manifest")

  # Global so that the EXIT trap still sees it
  response=$(mktemp)
  trap 'rm -f "$response"' EXIT
  status=$(curl --silent --show-error --output "$response" --write-out '%{http_code}' \
    --retry 5 --retry-delay 10 --retry-all-errors "https://registry.npmjs.org/$name/$version")

  case $status in
    404) npm publish "$tarball" --access public --provenance --ignore-scripts ;;
    200)
      published=$(jq -er .dist.integrity "$response")
      checked=$(integrity "$tarball")
      if [[ "$published" == "$checked" ]]; then
        echo "$name $version is already on npm with the integrity of the checked tarball, not publishing"
      else
        # ASSUMPTION: warn, not fail: a rebuilt native binary need not be bit-identical, and a
        # failure would keep a repeated run from ever finishing the release
        echo "::warning::$name $version is already on npm with integrity $published, not $checked of the checked tarball; not publishing"
      fi
      ;;
    *)
      echo "::error::the npm registry answered HTTP $status for $name $version" >&2
      return 1
      ;;
  esac
}

integrity() {
  echo "sha512-$(openssl dgst -sha512 -binary "$1" | openssl base64 -A)"
}

write_stubs() {
  cat >"$1/curl" <<'STUB'
#!/bin/sh
[ -z "${STUB_CURL_FAILS:-}" ] || { echo "stub: curl failed" >&2; exit 6; }
case " $* " in
  *" --retry "*) ;;
  *) echo "stub: curl called without --retry" >&2; exit 2 ;;
esac
for url; do :; done
[ "$url" = https://registry.npmjs.org/fastyaml-rs/1.2.3 ] || { echo "stub: unexpected URL $url" >&2; exit 2; }
while [ "$1" != --output ]; do shift; done
printf '%s' "$STUB_BODY" >"$2"
printf '%s' "$STUB_STATUS"
STUB
  cat >"$1/npm" <<'STUB'
#!/bin/sh
echo "$*" >>"$NPM_LOG"
STUB
  chmod +x "$1/curl" "$1/npm"
}

# expect pass|fail published|skipped NAME MESSAGE DIR STATUS BODY [STUB_VAR=1]
expect() {
  local want=$1 want_npm=$2 name=$3 message=$4 dir=$5 status=$6 body=$7 failure=${8:-STUB_NOTHING=1}
  local got=pass npm=skipped output log=$root/npm.log
  rm -f "$log"
  output=$(env PATH="$root/bin:$PATH" NPM_LOG="$log" STUB_STATUS="$status" STUB_BODY="$body" "$failure" \
    bash "${BASH_SOURCE[0]}" "$dir" 2>&1) || got=fail
  if [[ -f "$log" ]]; then
    npm=published
    [[ "$(<"$log")" == "publish $(cd "$dir" && pwd)/fastyaml-rs-1.2.3.tgz --access public --provenance --ignore-scripts" ]] ||
      npm="published as '$(<"$log")'"
  fi
  if [[ "$got" != "$want" || "$npm" != "$want_npm" || "$output" != *"$message"* ]]; then
    echo "self-test FAILED: $name (expected $want and $want_npm with '$message', got $got and $npm)" >&2
    echo "$output" >&2
    return 1
  fi
  echo "self-test ok: $name ($want, $npm)"
}

self_test() {
  local rc=0 same other='{"dist":{"integrity":"sha512-other"}}'
  root=$(mktemp -d)
  trap 'rm -rf "$root"' EXIT
  mkdir "$root/bin" "$root/dist" "$root/empty" "$root/two" "$root/package"
  write_stubs "$root/bin"
  printf '{"name":"fastyaml-rs","version":"1.2.3"}' >"$root/package/package.json"
  tar -czf "$root/dist/fastyaml-rs-1.2.3.tgz" -C "$root" package
  cp "$root/dist/fastyaml-rs-1.2.3.tgz" "$root/two/"
  cp "$root/dist/fastyaml-rs-1.2.3.tgz" "$root/two/fastyaml-rs-1.2.4.tgz"
  same='{"dist":{"integrity":"'$(integrity "$root/dist/fastyaml-rs-1.2.3.tgz")'"}}'

  expect pass published "unpublished version" "" "$root/dist" 404 '{}' || rc=1
  expect pass skipped "published version, same tarball" "already on npm" "$root/dist" 200 "$same" || rc=1
  expect pass skipped "published version, another tarball" \
    "::warning::fastyaml-rs 1.2.3 is already on npm with integrity sha512-other, not $(integrity "$root/dist/fastyaml-rs-1.2.3.tgz") of" \
    "$root/dist" 200 "$other" || rc=1
  expect fail skipped "registry error" "HTTP 500" "$root/dist" 500 '{}' || rc=1
  expect fail skipped "registry unreachable" "stub: curl failed" "$root/dist" 200 "$same" STUB_CURL_FAILS=1 || rc=1
  expect fail skipped "no tarball" "found 0" "$root/empty" 404 '{}' || rc=1
  expect fail skipped "two tarballs" "found 2" "$root/two" 404 '{}' || rc=1
  return "$rc"
}

if [[ "${1:-}" == "--self-test" ]]; then
  self_test
elif (($# == 1)); then
  publish "$1"
else
  echo "usage: $0 DIR | --self-test" >&2
  exit 2
fi
