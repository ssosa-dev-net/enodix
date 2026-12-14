#!/usr/bin/env bash
# Scratch-history tests for scripts/release-gate.sh: `npm run test:release-gate`.
# Each case builds a repository with a tagged release, adds one commit made
# now, and says whether the gate must stop a tag. There is no wait: a commit
# made a moment ago may be tagged.
set -uo pipefail

gate="$(cd "$(dirname "$0")" && pwd)/release-gate.sh"
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
failures=0

# new_repo <name>: a repository with a tagged release, 100 hours old.
new_repo() {
  repo="$root/$1"
  mkdir -p "$repo" && cd "$repo" || exit 1
  git init -q
  git config user.email t@example.com
  git config user.name t
  git config core.autocrlf false
  git config commit.gpgsign false
  git config tag.gpgsign false
  mkdir -p src .github/workflows .github/ISSUE_TEMPLATE
  printf 'version = "0.1.0"\nrussh = "0.5"\n' >Cargo.toml
  printf 'name = "a"\nversion = "1.0.0"\nchecksum = "aa"\n' >Cargo.lock
  echo one >src/main.rs
  echo "version: 0.1.0" >.github/ISSUE_TEMPLATE/bug_report.yml
  echo "on: push" >.github/workflows/ci.yml
  git add -A
  old=$(($(date +%s) - 100 * 3600))
  GIT_AUTHOR_DATE="$old +0000" GIT_COMMITTER_DATE="$old +0000" git commit -qm "feature"
  git tag v0.1.0
}

commit_now() {
  git add -A
  git commit -qm "$1"
}

# expect <fail|pass> <name>: the gate on HEAD, as a tag.
expect() {
  "$gate" HEAD tag >/dev/null 2>&1
  code=$?
  got=pass
  [ "$code" -eq 0 ] || got=fail
  if [ "$got" = "$1" ]; then
    echo "ok   $2"
  else
    echo "FAIL $2 (exit $code, wanted $1)"
    failures=$((failures + 1))
  fi
}

new_repo version-bump # the release's own bump, with the issue template
sed -i 's/0.1.0/0.1.1/' Cargo.toml Cargo.lock .github/ISSUE_TEMPLATE/bug_report.yml
echo "## 0.1.1" >CHANGELOG.md
commit_now bump
expect pass "a version bump made now can be tagged"

new_repo source-change
echo two >src/main.rs
commit_now code
expect pass "a source change made now can be tagged (no wait)"

new_repo dependency-bump
sed -i 's/0.5/0.6/' Cargo.toml
sed -i 's/aa/bb/' Cargo.lock
commit_now bump
expect pass "a dependency bump made now can be tagged (no wait)"

new_repo workflow-change
echo "on: [push, pull_request]" >.github/workflows/ci.yml
commit_now ci
expect pass "a workflow change made now can be tagged (no wait)"

new_repo changelog-fragment
mkdir -p changelog.d && printf 'Fixed\n\n- A fix [1].\n' >changelog.d/1-fix.md
commit_now fragment
expect fail "a tag with a changelog fragment left is refused"
git rm -q changelog.d/1-fix.md && echo "## 0.1.1" >CHANGELOG.md
commit_now "release the fragments"
expect pass "assembling and deleting the fragments lets the tag through"

new_repo shallow
shallow="$root/shallow-clone"
git clone -q --depth 1 "file://$repo" "$shallow" 2>/dev/null
if (cd "$shallow" && "$gate" HEAD tag >/dev/null 2>&1); then
  echo "FAIL a shallow clone must stop the gate"
  failures=$((failures + 1))
else
  echo "ok   a shallow clone stops the gate"
fi

new_repo bad-commit
if "$gate" nosuchcommit tag >/dev/null 2>&1; then
  echo "FAIL an unknown commit must stop the gate"
  failures=$((failures + 1))
else
  echo "ok   an unknown commit stops the gate"
fi

[ "$failures" -eq 0 ] || { echo "$failures failed"; exit 1; }
