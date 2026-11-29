# Changelog fragments

Every pull request that changes what a user, a contributor or a release
sees adds one file here, and nobody edits `CHANGELOG.md` between releases.
Name it `<issue number>-<short-slug>.md`, like `128-known-hosts.md`. The
issue number keeps two pull requests from picking the same name.

The file starts with one line naming the section: `Security`, `New`,
`Changed`, `Fixed` or `For contributors`. Then comes the entry as it should
appear, a bullet in plain sentences that ends with the issue number in
brackets. A file can hold more than one entry: repeat the section line.

    Fixed

    - The host key prompt no longer shows the wrong fingerprint after a
      reconnect [128].

A release lists the sections in the order above, Security first, on purpose:
what a user must read comes first. Do not write under "Unreleased" in
`CHANGELOG.md`; `check` and `release` fail on anything there.

`npm run changelog:check` validates every fragment and prints what the next
release will say. At release time `node scripts/changelog.mjs release <version>`
writes the entries into `CHANGELOG.md`, ordered by section and issue number,
and deletes the fragments.
