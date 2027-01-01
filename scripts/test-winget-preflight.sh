#!/usr/bin/env bash
# Exercise the actual WinGet preflight in the distribution workflow without
# network requests, credentials, artifacts or a publishing workflow run.
set -euo pipefail

workflow="$(cd "$(dirname "$0")/.." && pwd)/.github/workflows/distribute.yml"
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT

# Extract this step's literal run block; an absent or renamed step fails.
awk '
  /^      - name: Is the package in winget\?$/ { step=1; next }
  step && /^        run: \|$/ { body=1; next }
  body && /^          / { print substr($0, 11); next }
  body { exit }
' "$workflow" > "$root/preflight"
test -s "$root/preflight"
bash -n "$root/preflight"

# Execute only that block with a curl stub. Nothing can reach Komac.
cat > "$root/curl" <<'STUB'
#!/usr/bin/env bash
printf '%s\n' "$@" >> "$CALLS"
printf '%s' "$HTTP_CODE"
exit "$CURL_STATUS"
STUB
chmod +x "$root/curl"

package=ssosa-dev-net.enodix
path=manifests/s/ssosa-dev-net/enodix

expect() {
  local wanted=$1 http=$2 curl_status=$3 diagnostic=$4 code=0
  : > "$root/calls"
  output=$(PATH="$root:$PATH" WINGET_ID="$package" GH_TOKEN=stub \
    HTTP_CODE="$http" CURL_STATUS="$curl_status" CALLS="$root/calls" \
    GITHUB_OUTPUT="$root/output" GITHUB_STEP_SUMMARY="$root/summary" \
    bash -eo pipefail "$root/preflight" 2>&1) || code=$?
  if [ "$code" != "$wanted" ] || [[ "$output" != *"$diagnostic"* ]] ||
    [[ "$output" != *"$package"* || "$output" != *"$path"* ]]; then
    echo "FAIL HTTP $http, curl $curl_status: exit $code, expected $wanted"
    echo "$output"
    exit 1
  fi
  # One request, for the exact package; no control-package fallback.
  test "$(grep -c '^https://' "$root/calls")" = 1
  grep -Fxq "https://api.github.com/repos/microsoft/winget-pkgs/contents/$path" "$root/calls"
  grep -Fxq -- '--max-time' "$root/calls"
  grep -Fxq -- '30' "$root/calls"
  grep -Fxq -- '--retry' "$root/calls"
  grep -Fxq -- '2' "$root/calls"
  test ! -e "$root/output"
  test ! -e "$root/summary"
  echo "ok   HTTP $http, curl $curl_status: $diagnostic"
}

expect 0 200 0 "Found"
expect 1 302 0 "answered 302"
expect 1 404 0 "is missing"
expect 1 401 0 "answered 401"
expect 1 403 0 "answered 403"
expect 1 429 0 "answered 429"
expect 1 503 0 "answered 503"
expect 1 000 0 "answered 000"
expect 1 "" 0 "answered nothing"
expect 1 000 28 "curl exit 28"
expect 1 200 18 "curl exit 18"
expect 1 "" 6 "curl exit 6"
