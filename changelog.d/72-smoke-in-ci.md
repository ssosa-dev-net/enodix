Changed

- The end-to-end smoke test now runs in CI on a Windows runner for every
  pull request and push to `main`, clipboard steps included, and keeps its
  log and pictures when it fails. A release needs it green
  on the tagged commit, as part of the release gate's CI check [72].
