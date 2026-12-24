#!/usr/bin/env bash
# The part of the release gate (docs/dev/releasing.md, "The release gate")
# that a workflow can check. Run by .github/workflows/release.yml before
# anything is built; run it by hand in a clone to see where a tag would stand:
#
#   scripts/release-gate.sh <commit> [tag|dry-run]
#
# Checks, for the commit to be released:
#   1. CI (ci.yml) finished green on exactly that commit (needs GH_TOKEN and
#      GITHUB_REPOSITORY; skipped with a note when they are not set).
#   2. changelog.d/ holds no fragment: the release script has assembled them.
# With "dry-run" (a build by hand, which never publishes) the failures are
# printed as warnings and the script exits 0.
#
# There is no wait between the last merge and the tag. What it cannot check,
# and whoever cuts the release (the maintainer, or an agent on the
# maintainer's instruction) does: that the lab suite ran on this commit when
# what it checks has changed, with its result file on the release's ticket, or
# that the release notes say it did not run, and that no tag is cut in the
# middle of a wave.
set -euo pipefail

commit=${1:?usage: release-gate.sh <commit> [tag|dry-run]}
mode=${2:-tag}
failed=0

# A gate never passes by accident: needs a real commit and the full history.
given=$commit
commit=$(git rev-parse --verify "$given^{commit}") || { echo "release gate: no such commit: $given" >&2; exit 2; }
if [ "$(git rev-parse --is-shallow-repository)" = true ]; then
  echo "release gate: this clone is shallow; fetch the full history and the tags first." >&2
  exit 2
fi

fail() {
  if [ "$mode" = dry-run ]; then
    echo "WARNING (would stop a tag): $*"
  else
    echo "::error::release gate: $*"
    failed=1
  fi
}

# 1. CI on this commit.
if [ -n "${GH_TOKEN:-}" ] && [ -n "${GITHUB_REPOSITORY:-}" ]; then
  conclusions=$(gh run list --repo "$GITHUB_REPOSITORY" --workflow ci.yml \
    --commit "$commit" --json conclusion --jq '.[].conclusion' || true)
  if ! printf '%s\n' "$conclusions" | grep -qx success; then
    fail "CI has no green run on $commit. Wait for it, or re-run it, before tagging."
  elif printf '%s\n' "$conclusions" | grep -qx -e failure -e cancelled -e timed_out; then
    echo "note: CI also has a failed run on $commit; a green run exists, so the gate passes."
  else
    echo "CI is green on $commit."
  fi
else
  echo "note: no GH_TOKEN or GITHUB_REPOSITORY; CI status not checked."
fi

# 2. No changelog fragment left: the release script turns them into the
# version's section and deletes them, so one left means it was not run.
left=$(git ls-tree -r --name-only "$commit" -- changelog.d | grep -v '^changelog\.d/README\.md$' || true)
if [ -n "$left" ]; then
  fail "changelog.d/ still holds fragments (${left//$'\n'/ }); run node scripts/changelog.mjs release <version> first."
fi

exit $failed
