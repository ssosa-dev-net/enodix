# Contributing to enodix

Thank you for helping. Bug reports, ideas and pull requests are all welcome.

## Reporting a problem or an idea

Open an issue. For a problem, say what you did, what you expected and what
happened, with the enodix version, the operating system and, for a device
session, the device's platform and software version. Leave out passwords,
keys, addresses and configurations you would not publish.

## Building from source

You need Node.js, [rustup](https://rustup.rs/) and the
[Tauri 2 prerequisites](https://v2.tauri.app/start/prerequisites/) for your
system. rustup installs the Rust that `rust-toolchain.toml` names the first
time `cargo` runs in the clone. The tests run with [cargo-nextest](https://nexte.st/): install it
with `cargo install cargo-nextest --locked` or a prebuilt binary. Then, from
a clone:

```sh
npm install          # JavaScript dependencies
npm run app:dev      # run the app with live reload
npm run check        # format check, lint and every test
npm run app:build    # build the app, without installers
```

`npm run test:python` runs the Python bridge tests and `npm run test:linux`
the Linux checks. The maintainer pages under [docs/dev](docs/dev) cover the
[containerlab device suite](docs/dev/containerlab.md), the
[Linux checks](docs/dev/linux.md) and [making a release](docs/dev/releasing.md).
[docs/demo-workspace](docs/demo-workspace) is the example network the
screenshots in the documentation come from.

## Pull requests

1. Talk about larger changes in an issue first, so the work fits the plan.
2. Build and test from a clone: `npm install`, then `npm run check` (format
   check, lint and every test) must pass. `npm run test:python` covers the
   Python bridge and `npm run test:linux` the Linux checks. CI runs the
   same checks on Linux and Windows for every pull request
   (`.github/workflows/ci.yml`); a pull request is merged once they pass.
   When it changes documentation only (`scripts/docs-only.mjs` says what
   counts), CI checks the documents and leaves out the build and the tests.
   The end-to-end smoke test (`scripts/smoke.mjs`) runs there too, as the
   "Smoke test (Windows)" job, and must pass. A pull request that adds or
   changes a screen adds its smoke steps in the same pull request, in the
   area they belong to (`scripts/smoke/`, "The smoke test" below): the
   screen is not covered, and the pull request not ready, until the test
   drives it. The containerlab device suite and the installer checks need
   a lab or Windows Sandbox, so the maintainer runs them before a release. A new or updated dependency must
   also pass `cargo deny check` (known vulnerabilities, licences and
   sources, set in `deny.toml`), `npm audit --omit=dev` and, for the Python
   libraries of `python/constraints.txt`, `pip-audit`; CI runs them
   (`.github/workflows/dependencies.yml`), and again every week. CodeQL
   looks for security faults in the code that ships
   (`.github/workflows/codeql.yml`); `.github/codeql/config.yml` names the
   tests it leaves out. An npm
   package that is built into the app goes in `dependencies`, not
   `devDependencies`, or it is neither audited nor in the third-party
   notices.
3. Tests check what a user would see, through `enodix-core`'s public API;
   extend the test harness in `crates/core/tests/support` rather than
   mocking internals. A test waits for the thing itself, with a long limit,
   never for a time ("Tests on a busy machine" below). The other rules the
   code depends on are in [Rules every change keeps](docs/dev/rules.md); the
   review checks them.
4. Add a changelog fragment: one small file in `changelog.d/` named
   `<issue number>-<short-slug>.md` (format in its README), and leave
   `CHANGELOG.md` alone. `npm run changelog:check` validates it.
   `npm run docs:check` fails when a document or a comment names a document
   that is not in the repository.
5. Keep each pull request to one change, and say in its description what
   it changes and how you checked it.
6. Agree to the Contributor Licence Agreement below, by ticking its box in
   the pull request (once per pull request).

## Tests on a busy machine

The tests run side by side, on CI beside each other's builds, and there a step
that takes a millisecond can take seconds. A test that counts on the time fails
now and then, for a pull request that has nothing to do with it. There are no
retries: they would hide the real faults that show the same way. So:

- Wait for the thing itself (a state, a line, a file, a connection), never for a
  time in which it should have happened by then.
- Give the wait a long limit, a minute rather than two seconds. It costs nothing
  while the test passes.
- That something does **not** happen can only be watched for a while. Wait
  first for something that comes after it, if there is such a thing: an
  answer to a later question, an entry in a log.
- To say that something is quick, compare it with what it would take if it were
  not, and leave room; or measure it again before calling it slow.
- A port that the test let go of can be given to another test at once. A test
  that needs it again uses an address of its own (`own_loopback` in
  `crates/core/tests/support`).

`npm run stress` repeats the tests beside a running build and lists those that
failed, the worst first:

```sh
npm run stress                               # every test, five times
npm run stress -- --rounds 50 serial_jobs    # the tests with that in their name
```

The [Nightly workflow](.github/workflows/nightly.yml) does so every night, on
Linux and on Windows. The list is in the run's summary, over the nights of the
last month, and the night fails when a test failed that had failed before.
Something that fails there is a fault until it is explained: of the test, or of
the app.

## The smoke test

`scripts/smoke.mjs` starts the built app beside servers of its own and drives
its windows as a user would, on Windows. It is a row of areas, listed in order
in `scripts/smoke/areas.mjs`: each is a function in one of the files beside it,
and says there which state it starts from and which earlier areas it needs.

```sh
npm run app:build                      # after each change to the app
npm run smoke                          # every area, in one row
npm run smoke:alone -- jobs filesTab   # these, each with an app of its own
npm run smoke:check                    # the table and the names, on any system
```

Set `SMOKE_ONLY=<area>` for one area with those it needs, or
`SMOKE_GROUP=<group>` for what one of CI's jobs runs; `npm run smoke:hidden`
does either out of sight. When an area fails, the last lines say how to repeat
it.

- A step for a screen goes in the area of that screen. A new area also gets a
  line in the table, in the group whose job is the shortest.
- An area must run alone. If it uses a host, a login or a session another area
  made, name that area under `needs`.
- A pull request runs the groups side by side. `main` runs everything in one
  row, which finds what one area leaves behind for the next, and the Nightly
  workflow runs every area alone.

## AI tools

enodix is developed with the help of AI tools, mainly Claude. They write and
change code, tests and documentation, look for faults, review pull requests
and carry out other work the maintainer gives them. The maintainer decides
what enodix does and when a version is released, sets the rules for what is
merged, and is responsible for all of it.

Work done with these tools goes through the same steps as any other. Each
change is a pull request, and the automated checks on Windows and Linux must
pass before it is merged. The project's rule is also a
[review apart from the work that wrote it](docs/dev/releasing.md#review-of-every-pull-request-before-it-merges),
with its result in a comment on the pull request. An AI tool usually does that
review too, one that did not write the change. Older pull requests do not all
have a review on record. A release also has to pass
[the release gate](docs/dev/releasing.md#the-release-gate).

You may use AI tools for a contribution. If you do:

- Read and understand all of it before you send it. You answer for it as if
  you had typed it yourself, and the Contributor Licence Agreement below
  covers it in the same way.
- Say in the pull request's description which parts a tool wrote and how you
  checked them. Help with spelling or completing a line needs no mention.
- Never give a tool passwords, keys, addresses or configurations of a real
  network for this work.
- Leave lines that credit a tool, such as `Co-Authored-By`, out of commit
  messages. A commit names the people who answer for the change; the use of
  tools is said here and in the pull request.

## Fuzzing

What a device sends is read by parsers that must take any bytes: telnet
options, XMODEM, YMODEM and ZMODEM, the answers to SCP and SFTP, and the
terminal output that becomes a log's text. So are the answers of a proxy, the
requests to the temporary TFTP and FTP servers, and files that somebody else
may have written: those of a workspace, a file to import, and the known host
keys and certificates. Each has a fuzz target in `fuzz/`, which feeds it
inputs a fuzzer makes up. What the target runs, and the rules that must hold
for every input (a bound on what is kept, no file outside the folder chosen,
no wait without end), is in `crates/core/src/fuzzing.rs` and the `fuzzed.rs`
beside each parser.

The "Nightly" workflow runs each target for five minutes every night, and the
property tests (`crates/core/tests/properties.rs`: a planted secret is never
in a masked configuration, a guarded command is found however it is spaced)
on many more inputs than a pull request does. To run the targets yourself, on
Linux, macOS or in WSL:

```sh
cargo install cargo-fuzz --locked --version 0.13.2
npm run fuzz                               # every target, a minute each
npm run fuzz -- zmodem scp --seconds 600   # these two, ten minutes each
```

The first run installs the nightly Rust that `fuzz/rust-toolchain.toml` names
and builds the core for it, which takes several minutes.

When a target fails, the input is in `fuzz/artifacts/<target>/` (for a night's
run, among its artifacts, and in its log in base64). To see it fail again, and
to cut it down (the limits are those of `scripts/fuzz.mjs`):

```sh
cd fuzz
cargo fuzz run --fuzz-dir . --codegen-units 16 <target> artifacts/<target>/<input> \
  -- -timeout=10 -rss_limit_mb=1024 -malloc_limit_mb=64
cargo fuzz tmin --fuzz-dir . --codegen-units 16 <target> artifacts/<target>/<input> \
  -- -timeout=10 -rss_limit_mb=1024 -malloc_limit_mb=64
```

Then copy it to `fuzz/seeds/<target>/` under a name that says what it does, and
fix the parser in the same pull request, or open an issue. Every file there is
run by `cargo test -p enodix-core --lib fuzzing`, a part of `npm test`, so the
input is an ordinary test from then on. That test has no limit on memory and a
wide one on time (a minute): an input that failed for being slow or large needs
a test of its own as well, on what the parser keeps or does. A property test
that fails prints the shortest input that breaks its rule: add that one to the
tests of masking or of the command guard.

A new parser of bytes that somebody else sends or wrote gets a target of its
own: a driver beside it, a line in `crates/core/src/fuzzing.rs`, a file in
`fuzz/fuzz_targets/` with its entry in `fuzz/Cargo.toml`, and seeds from the
inputs its tests use.

## Contributor Licence Agreement

enodix is published under the GNU General Public License, version 3. Its
author, Sergio Sosa ("the maintainer"), also wants to keep the freedom to
offer it under other terms later, for example a commercial licence for a
company that cannot use the GPL. This agreement is what makes that possible
for code you contribute. It does not take your copyright away: you keep it,
and you can use your contribution however you like.

By submitting a contribution (any code, documentation or other material you
send to this project, through a pull request or otherwise), you agree that:

1. **Copyright licence.** You grant the maintainer, and anyone the
   maintainer licenses enodix to, a perpetual, worldwide, non-exclusive,
   royalty-free, irrevocable licence to use, copy, modify, publish,
   distribute, sublicense and relicense your contribution, under the GPL or
   any other licence, open source or not.
2. **Patent licence.** If you hold a patent that your contribution
   infringes, you grant the same people a perpetual, worldwide,
   non-exclusive, royalty-free, irrevocable licence under it to make, use,
   sell and distribute your contribution as part of enodix.
3. **It is yours to give.** The contribution is your own original work, or
   you have the right to submit it under these terms and you say where it
   came from. If your employer or anyone else has rights in work you make,
   they have allowed this contribution, or have waived those rights.
4. **No promise either way.** The maintainer does not have to use your
   contribution. You give it as it is, with no warranty, and you do not
   have to support it.
5. **It stays open.** Whatever else happens, every contribution that is
   included in enodix remains available under the GNU General Public
   License, version 3, or a later version of it, or another licence the
   Open Source Initiative approves.

If you cannot agree to this, say so in an issue before sending the work, and
we will find another way.
