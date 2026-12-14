Changed

- The release process has a gate: CI (the smoke test included) green on the
  tagged commit and on record, the lab suite's output when the lab is
  reachable, and a pre-release first. The release workflow now checks CI
  and that no changelog fragment is left before building, publishes only
  pre-releases and no longer starts the PyPI and winget upload by itself.
  The maintainer, or an agent on the maintainer's instruction, tags (signed),
  promotes and runs that upload; every pull request's review is written down
  in `docs/dev/releasing.md` [76].
