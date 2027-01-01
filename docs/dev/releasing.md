# Making a release

A release is built with `npm run release` (`scripts/release.mjs`): on
Windows the Windows files, on Linux the Linux packages. From Windows,
`npm run release:linux` (`scripts/release-linux.mjs`) builds the Linux
packages in WSL and puts them beside the Windows files. The scripts build
and check the files; they never upload, tag or publish anything. You
publish by hand, as described below.

## Pre-releases (no release key yet)

Until the release key exists (below), releases are unsigned pre-releases:

```
npm run release -- --unsigned
npm run release:linux -- --unsigned
```

These need no key and no environment variables and write to
`target/dist/<version>-unsigned/`: the installer, the portable zip, the
Linux packages and `SHA256SUMS.txt`, with no `.sig` and no `latest.json`.
The app in them has no updater and no release server, so it never checks
for or installs an update; people install the next version by hand.
Versions 0.1.0 to 0.5.0 were made this way and published on the tracker's
release page as pre-releases. The first signed release starts the updater:
copies of a pre-release cannot update themselves to it.

Steps 1, 2, 4 and 5 of "Each release" below apply as they are; step 3 is the
two commands above, and there is no `latest.json` to publish.

## What a release contains

`target/dist/<version>/`:

| File                                 | Purpose                                                                          |
| ------------------------------------ | -------------------------------------------------------------------------------- |
| `enodix_<version>_x64-setup.exe`    | NSIS installer, per user (no administrator rights); installs `enodix-cli.exe`, `LICENSE` and `THIRD-PARTY-NOTICES.txt` beside the app and the Python wheels in `python\` (see "The installer" below). |
| `enodix_<version>_x64-setup.exe.sig`| The updater signature of the installer (made with the release key).              |
| `enodix_<version>_x64-portable.zip` | `enodix.exe`, `enodix-cli.exe`, `python\enodix-<version>-py3-none-any.whl` (the Python bridge), the wheel of pyeapi beside it, `portable.txt` (makes the copy portable: it only notifies), README, `LICENSE`, `THIRD-PARTY-NOTICES.txt`.|
| `enodix_<version>_arm64-setup.exe`, `.sig`, `enodix_<version>_arm64-portable.zip` | The same for Windows on ARM (ARM64, #172). |
| `latest.json`                        | The update manifest the app checks (Tauri updater format, plus `page`): `windows-x86_64` and `windows-aarch64`. |
| `enodix_<version>_amd64.deb`        | Debian/Ubuntu package: `/usr/bin/enodix`, `/usr/bin/enodix-cli`, the wheels in `/usr/lib/enodix/python/`. |
| `enodix-<version>-1.x86_64.rpm`     | Fedora/RHEL/openSUSE package, the same files.                                    |
| `enodix_<version>_amd64.AppImage`   | One file that runs without installing; `enodix-cli` and the wheels are inside it. |
| `enodix_<version>_arm64.deb`, `enodix-<version>-1.aarch64.rpm`, `enodix_<version>_aarch64.AppImage` | The same for Linux on ARM64 (#172). |
| `*.deb.asc`, `*.AppImage.asc`       | The signatures of the Linux packages, once their key exists ([Signed Linux packages](linux-repositories.md)). An .rpm holds its own. |
| `SHA256SUMS.txt`                     | SHA-256 of every other file, in `sha256sum` format.                              |
| `enodix_<version>_sbom-*.cdx.json`  | CycloneDX bills of materials, written by the release workflow only (below).      |

`npm run release` builds for the architecture of the computer it runs on
(x64 or ARM64, #172): no cross-compiling. Each platform's build for its
architecture replaces only its own files in the folder; a Windows build adds
its platform to `latest.json` and keeps the other architecture's entry of
the same version (`scripts/release-files.mjs`); `SHA256SUMS.txt` is
rewritten to list everything there, so the order of the builds does not
matter. From your own computer you build your architecture's files; the
release workflow builds all four on GitHub's x64 and ARM64 runners, and
its `collect` job puts the two Windows builds' `latest.json` together,
refusing the result unless it holds exactly `windows-x86_64` and
`windows-aarch64`, each with a non-empty signature and the url of its own
architecture's installer (`npm run test:release-files`). The Linux packages are neither signed for the
updater nor listed in `latest.json`: on Linux the app only announces a new
version (see below), and people update with their package manager or a new
AppImage.

The script also checks the installer's signature against the public key
the app is built with, the same way the updater will, and stops if they do
not match (a release signed with the wrong key would strand every installed
copy).

The script also builds the wheel of pyeapi, a library NAPALM needs that is
published as a source package only (`scripts/pyeapi-wheel.mjs`). It
downloads that package from `files.pythonhosted.org`, checks its SHA-256,
and stops if the wheel is not the one `python/constraints.txt` lists. The
wheel is in the third-party notices, not in the bills of materials.

`npm run app:build` does not build it: to try NAPALM in the Python setup of
such a build, run `node scripts/pyeapi-wheel.mjs` first.

The release workflow also writes the bills of materials (CycloneDX 1.5,
JSON) and, from a tag, attests every published file (below, "Releasing
with GitHub Actions"); `npm run release` does neither.

Releases are not code-signed (Authenticode) yet; the README explains the
SmartScreen prompt. Signing through Azure Artifact Signing starts at the
public launch.

## Once, before the first release: the updater signing key

The installed app installs an update only if it is signed with the release
key: the public half is built into the app, the private half signs each
release. **If the private key or its password is lost, installed copies can
never update again**: every user would have to download and reinstall by
hand. If it leaks, anyone who can serve a manifest to users can push them
software. So:

1. Create it outside the repository, with a strong password:

   ```
   npx tauri signer generate -w "%USERPROFILE%\.enodix-release\enodix-updater.key"
   ```

   This writes `enodix-updater.key` (private, encrypted with the password)
   and `enodix-updater.key.pub` (public).

2. Keep the password in your password manager.

3. Back up the private key file **and** the password to two places that are
   not this computer, for example the password manager (as an attachment)
   and an encrypted USB stick kept elsewhere. Check that the backup opens.

4. Never commit the private key. `.gitignore` ignores `*.key`, and the
   release script refuses a key inside the repository.

5. Copy the public key into the repository and commit it:

   ```
   copy "%USERPROFILE%\.enodix-release\enodix-updater.key.pub" src-tauri\updater-key.pub
   ```

   The release script builds it into the app. (It can also be given with
   `ENODIX_UPDATER_PUBKEY`.)

6. Write down here where the key and its backups are (not the password):

   - Private key: created 2026-11-22 (key ID `9DF68927ED1EF3E2`, the public
     half is `src-tauri/updater-key.pub`); kept by the maintainer outside
     the repository, and as the secret `TAURI_SIGNING_PRIVATE_KEY` of the
     `release` environment for the release workflow
   - Backups: with the password, in the maintainer's password manager; and
     since 2026-12-27 a copy of the key file in an encrypted vault, made after
     the key and its password were checked to work

Also decide once **where `latest.json` is published**: one address that
never changes, because every installed copy keeps asking it. It must be
https with a certificate Windows trusts (the app uses the Windows
certificate store; a self-signed certificate on a private server fails the
check, harmlessly but always). On GitHub,
`https://github.com/<owner>/<repo>/releases/latest/download/latest.json`
always serves the newest release's file; check that your host offers an
equivalent, or publish the file at a fixed address yourself. enodix uses
that GitHub address: the release workflow below sets it from the
repository, so a release must be a normal one, not a pre-release (GitHub's
"latest" skips pre-releases).

For the release workflow, the key is also kept as two secrets of the
repository's `release` environment (Settings, Environments, release), which
only tags `v*` and the `main` branch may use: a workflow run from any other
branch cannot read them. Set them with `gh`, so that the password is pasted
and never written down:

```powershell
Get-Content -Raw "$env:USERPROFILE\.enodix-release\enodix-updater.key" | gh secret set TAURI_SIGNING_PRIVATE_KEY --env release --repo <owner>/enodix
gh secret set TAURI_SIGNING_PRIVATE_KEY_PASSWORD --env release --repo <owner>/enodix
```

The release script itself takes the key and its password out of its
environment before it builds anything, and gives them to one program only,
`tauri signer sign`, run on the finished installer: the build (every crate's
build script, the npm tools) is not given them. They run on the same
machine, though, so what the lock files pin is part of what is trusted.

### If the updater key is lost or leaks

What happens to the copies people have installed, by what went wrong, when
they were built without a spare key (next section; with one, sign with that
instead):

- **Lost** (the key file or its password, with every backup). Nothing
  breaks on their computers: installed copies keep working and keep asking
  for `latest.json`. But the public key built into them accepts only
  installers signed by the lost key, so no new release can ever be
  installed by their updater. A new key's release would be refused by every
  installed copy ("the signature does not match"), and the notice's
  **Install and restart** would fail. Every user has to download the new
  installer from the release page and run it by hand once; that installer
  carries the new public key, and from then on updates work again. Installed
  copies cannot be told by the app itself, so say it where people look: the
  README, the release notes and the release page. The repository's secrets
  `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` are
  not a backup: GitHub never shows a secret again.
- **Leaked.** Anyone with the key can sign an installer, and anyone who can
  also serve a manifest to users (the GitHub release address, a hijacked
  account, a network position) can push it to every installed copy. Treat it
  as lost: change the secrets, make a new key, ship a new public key by
  hand-installed release as above.
- **Public key changed on purpose** (rotation): the same as lost, so rotate
  only with the step above planned.

Where the key and its backups are: the private key file's location and the
repository secrets are step 6 of "Once, before the first release" above, and
so are the backups.

> **OWNER TODO:** confirm here that a copy of the encrypted vault is kept away
> from the daily computer, and that the release key in it was opened once
> (`npm run update-key:check -- <key file>`).

### The spare key

The app can be built with a second public key, `src-tauri/updater-spare-key.pub`,
which installed copies trust beside the release key (#175). If the release key
is lost or leaks, the next release is signed with the spare key, and every
copy that knows it updates itself: nobody has to install by hand. How to make
it, how to use it on that day and what it does not cover is in
[The spare update key](spare-update-key.md).

Its private half (key ID `EE556494E82196E4`, made 2026-12-27) is kept by the
maintainer in an encrypted vault, not in GitHub's secrets.

> **OWNER TODO:** confirm here that a second copy is kept somewhere else, and
> that it was opened once.

## Checking the update path

The installer check in Windows Sandbox also checks the update path (#88),
with a throwaway key made for the run, never the real one:

```
npm run test:update:build
npm run test:installer:sandbox -- --old <folder>\enodix_<previous>_x64-setup.exe --update target\update-path
```

`test:update:build` builds two signed installers with
`scripts/release.mjs`: an old one (version 0.0.1) and a new one (the current
version), both with two test public keys (a release key and a spare one) and `https://localhost:8443/latest.json`
built in, which is how a release is built too (the address and key are build
settings; no run-time setting changes the key). It
replaces `target/release/enodix.exe`. In the sandbox, which trusts a
certificate it makes for localhost, a server offers (a) the **old** signed
installer under version 99.0.0: the notice shows, Install and restart fails
and the installed copy stays as it is; (b) the new installer: the
installed old copy installs it by itself and the new version starts; and
(c), to the old copy installed again, the new installer signed with the spare
key (#175): it installs that too. It takes about ten minutes more than the plain installer check. Paste its output into
the release's ticket.

What it cannot show, which is yours to do on a release (**owner steps**), since
only you hold the real key:

1. Before the first signed release, and after any change to the updater key,
   the endpoint or the release workflow: publish the pre-release, then on a
   computer with the previous signed release **installed from its setup.exe**
   (a copy of a pre-release has no updater), set
   `ENODIX_UPDATE_ENDPOINT` to the pre-release's `latest.json` (the app reads this variable when it runs and it
   then asks that address instead of the built-in one, if it is an `https://`
   address, as a release's is; only the manifest's
   source changes, since the public key built into the app still checks
   every signature),
   start the app, and see the notice and **Install and restart** work. It
   is step 6 of "Each release" with the real key; the script's own check of
   the installer's signature against `src-tauri/updater-key.pub` (see "What a
   release contains") already stops a wrong-key release before upload.
2. After promoting the pre-release, step 6 of "Each release": an installed
   copy of the previous version offers the update and installs it.

## Releasing with GitHub Actions (the usual way)

`.github/workflows/release.yml` builds the Windows files and the Linux
packages on GitHub's runners with `npm run release`, each for x64 and for
ARM64 on a runner of that architecture (`windows-latest`, `windows-11-arm`,
`ubuntu-22.04`, `ubuntu-22.04-arm`; #172), signs the installers for the
updater with the secrets above, puts the two Windows builds' `latest.json`
together into one, and publishes a GitHub Release with
every file, `latest.json` included, the version's section of
`CHANGELOG.md` and `SHA256SUMS.txt` as its notes. The release is always
published as a **pre-release**: GitHub's "latest" skips pre-releases, so
no installed copy is offered the update until you promote it (see "The
release gate"). It refuses a tag that does not match the version in
`Cargo.toml`, or a version the changelog has no section for, and, before
building anything, one that fails the gate's automatic checks.

Beside the builds (#175):

- The `sign-linux` job signs the Linux packages, once the repository holds the
  public half of a key for them; until then it hands them on as they are
  ([Signed Linux packages](linux-repositories.md), #174).
- The `sbom` job writes the bills of materials with `cargo-cyclonedx`
  (pinned in the job; `taiki-e/install-action` installs the project's
  release binary fresh each run, checked against a SHA-256 digest) and
  npm's own `npm sbom`:
  the Rust tree of the app and of `enodix-cli` for each target the release
  builds, Cargo.lock resolved for that target, and the npm tree from
  `package-lock.json`. They are dated by the commit, so the same commit
  gives the same files.
- The `collect` job takes each build's files (below) and writes
  `SHA256SUMS.txt`; a run by hand stops there.
- From a tag push, the `attest` job (the only one with `id-token: write`
  and `attestations: write`, and nothing else) has GitHub attest every
  file `collect` gathered, with `actions/attest-build-provenance`, before
  `publish` checks those same files against `SHA256SUMS.txt` (every file
  listed there with its digest, nothing more) and uploads them. Users
  check a file with `gh attestation verify` (`docs/guide/install.md`,
  "Verify a download"). Attest and publish run only on a tag push: a run
  by hand, on `main` or on a tag ref, rebuilds files whose bytes differ
  from the published ones, so it neither attests nor publishes them.
- **No caches.** None of the release jobs restores or saves a cache
  (Rust's `target/`, Swatinem's `rust-cache`, setup-node's npm cache):
  those jobs hold the updater key or make the published files, and a
  cache written by a run on `main` (or any branch) would otherwise reach
  a tag's build unchecked. The cost is build time: each build now
  compiles every crate and installs every npm package from scratch. With
  the caches, the Windows and Linux builds of 0.7.0 to 0.9.0 took 5 to 13
  minutes each; how much longer a cold build takes on the release runners
  is not measured yet (the first tag after #175 will show it; each job
  has a 90 minute limit). CI keeps its caches (`ci.yml`).

1. On a branch, set the version and the changelog (step 1 of "Each release"
   below), open a pull request and merge it once CI passes.
2. On a computer of the maintainer's, from the merged `main`: the checks CI
   cannot run, the containerlab suite (`npm run test:lab`, when the
   gate below asks for it) and the installer check in Windows Sandbox with
   the previous release (step 4 below, built with `npm run release -- --unsigned`).
3. If the workflow changed since the last release, try it first: Actions,
   Release, Run workflow, on `main`. It builds and signs every file and
   keeps them as the run's artifacts; it never publishes or attests (only
   a tag push does, even if the run by hand is started on a tag).
   The publish job takes from each platform only the files its build is
   meant to give, under their names, and publishes nothing if one is
   missing or anything else is there.
4. Make sure the gate's conditions hold ("The release gate" below), then tag
   the merged commit and push the tag; the workflow publishes a pre-release.
   The run waits for the maintainer's approval on its page twice (condition 6):
   for the Windows builds, then, once the Linux builds are done, for "Sign the
   Linux packages". Nothing is published before both. The tag is signed, with the key git is configured to sign with:

   ```
   git tag -s v<version> -m "<product> <version>"
   git push origin v<version>
   ```

5. Check the attestations on the pre-release's files, from a folder with
   every file of the release downloaded
   (`gh release download v<version> --repo ssosa-dev-net/enodix`):

   ```sh
   for f in enodix[_-]*; do gh attestation verify "$f" --repo ssosa-dev-net/enodix \
     --signer-workflow ssosa-dev-net/enodix/.github/workflows/release.yml \
     --source-ref refs/tags/v<version> --deny-self-hosted-runners || echo "FAILED: $f"; done
   ```

   Each file must say `Verification succeeded!` (also `latest.json` and
   `SHA256SUMS.txt`), and each `*.cdx.json` must open as JSON listing
   components. Then attach the evidence to the release's ticket and promote
   the pre-release (see "The release gate"). Then step 6 below (an installed copy of the
   previous version offers the update), step 7 (the baseline) and step 8 (clean up).
6. After promoting, run the Distribute workflow by hand (next section). Approve
   its "Linux repositories" job when it asks, which it does even while there is
   no key for the Linux packages. Check that its run is green, and follow the winget pull request it opens until
   Microsoft's moderators merge it.

Tagging, promoting and running Distribute are the maintainer's to do, or an
agent's acting on the maintainer's instruction for that release. Either way
the tag is signed (`git tag -s`), and the gate below holds first.

The steps below are the same release built and published from your own
computer, for when GitHub's runners are not available.

## The release gate

Decided on 2026-11-28 (ticket #76) after 0.8.0 shipped two regressions that
a smoke run would have caught, and changed on 2026-12-14: there is no longer
a wait between the last merge and the tag. Since 2026-12-24 (#491) a lab run
is needed again whenever what it checks has changed: 0.9.0 went out without
one. Nothing is tagged until all of this holds:

1. **Evidence on record.** On the release's ticket, attached or pasted: the
   green CI run on the commit to be tagged (the smoke test is part of it: the
   "Smoke test (Windows)" job) and the lab run of condition 2. A
   local `npm run app:build && npm run smoke:hidden` is only needed when that job cannot run or a step needs repeating. A pull
   request that adds or changes a screen adds its smoke steps
   (`scripts/smoke/`) in the same pull request; the release gate counts on
   the smoke job having something to check. The installer checks of step 4 of
   "Each release" go there too.
2. **A lab run on that commit**, when what it checks has changed since the
   last one: sessions and logins, jobs, config backups, file transfers, the
   platform definitions, the workspace, tunnels, or the SSH library. This
   lists such changes, in a bash shell (Git Bash on Windows). `<last>` is the
   commit of the newest result file of a whole run that passed, without
   changes in the tree; without such a file a run is needed:

   ```sh
   git diff --stat <last> HEAD -- Cargo.toml Cargo.lock python/enodix \
     crates/core/Cargo.toml crates/cli/src/tunnel.rs \
     crates/core/src/{session,job,files,credentials,configs,tunnel,steps} \
     crates/core/src/{job,files,credentials,configs,tunnel,steps}.rs \
     crates/core/src/{workspace,workspace.rs} \
     crates/core/src/{known_hosts,known_hosts.rs,logging,logging.rs} \
     crates/core/src/{platform,past_prompt,enrich,keys}.rs
   ```

   (The new version number in `Cargo.toml` and `Cargo.lock` does not count.) If anything else
   is listed, run `npm run test:lab` on the commit to be tagged and attach its
   [result file](containerlab.md#the-result-file) to the ticket, or each file
   if the lab was checked in several runs. A failed check stops the tag.

   If there is a reason to go without a run, the release notes say so, where
   users see it: before the release pull request, add a changelog fragment
   under "Changed" that says this version was not checked on real devices,
   why, and which version was last. The ticket names what the run would have
   covered. A lab that cannot be reached is such a reason; it is never
   passed over in silence.
3. **A measurement**, when a Windows computer can make one: how fast the window
   is and how much memory it takes, against the release before. See
   [Measuring a release](#measuring-a-release). A figure that is 20 percent
   worse or more needs an explanation on the ticket before the tag.
4. **Pre-release first.** The workflow publishes every release as a
   pre-release (`--prerelease`, never `--latest`), so the updater and
   `releases/latest` do not see it. Promote it (edit the release, untick
   "pre-release", tick "latest") only after the evidence is attached and the
   release has been installed from its files. Then run Distribute.
5. **No tag mid-wave.** Tag only when the wave of tickets is finished and
   CI, smoke job included, has passed on that very commit (and the lab run,
   when condition 2 asks for one). Any later merge, a fix included, means they
   are run again.
6. **The maintainer approves the signing.** The jobs that hold a key (the two
   Windows builds and "Sign the Linux packages") wait on the run's page until
   the maintainer approves them under "Review deployments"; a run by hand waits
   too, and so does the Distribute job that signs the Linux repositories. Only
   an administrator of the repository can push the `v*` tag that starts a
   release (#175, and "What the maintainer sets by hand" below).

The maintainer, or an agent acting on the maintainer's instruction, checks
these, tags, promotes and runs Distribute.

What `.github/workflows/release.yml` enforces by itself, in its `gate` job
(`scripts/release-gate.sh`, which you can also run in a clone:
`scripts/release-gate.sh HEAD dry-run`; its cases are in
`npm run test:release-gate`), before the Windows and Linux builds
start and so before the `release` environment's secrets are used: CI
finished green on the tagged commit (`ci.yml` only: the Dependencies
workflow stays a manual check, step 2 of "Each release"), and no changelog
fragment is left in `changelog.d/`. It refuses a shallow clone and a commit
it cannot find. CI cancels a run on `main` when a newer merge lands: a
commit overtaken that way has no green run, and the gate refuses it until
CI is re-run on that commit. It also publishes only pre-releases, and does
not start Distribute. A run by hand (not a tag) prints the gate's failures
as warnings and goes on, since it publishes nothing. It cannot tell whether
the smoke output, the lab's result file and the measurement exist, or whether the wave is
over: those are for whoever cuts the release.

### Measuring a release

`scripts/measure.mjs` starts the built app several times, with a made-up
workspace of thousands of hosts and with busy terminals, and writes down times,
frames per second and memory (#505). It needs Windows, and about the same quiet
from the computer each time: close other programs, and build nothing meanwhile.

**Before the tag**, on the commit to be tagged. Unpack the portable zip of the
last release into a folder first, and give that folder:

```
npm run app:build
npm run measure:hidden -- --against <folder with the last release's enodix.exe>
npm run measure:hidden -- --hosts 20000 --folders 200 --parts hosts --against <the same folder>
```

The two versions take turns, so other work on the computer slows both alike.
Paste both tables (they are at the end of `target/measure-hidden.log`, which
the second run writes anew) into the release's ticket. Then read the column
**change**:

- **20 percent worse or more, in a row that says `WORSE`**: find out why before
  the tag. Either it is fixed, or the ticket says what users get for it. Worse
  means more for a time, for memory (`heap...MB`) and for page elements
  (`...DomNodes`), and less for `...Fps` and `...MBps`.
- **`WORSE` by less than that**: name it on the ticket.
- **20 percent or more without `WORSE`**: the script says `WORSE` only from a
  limit of its own on (25 percent for most figures, 50 for the longest frames,
  and some more for small ones), and not when the runs differed among themselves
  by as much. Run it once more. If it stays, treat it as the first case, unless
  it is a time below 100 ms or less than 10 MB of memory.
- **`NOT JUDGED`** at the end gives the reason, most often a busy computer. Run it
  again later; it is no pass.

If no computer can make the measurement, the ticket says so and why. That does
not stop the release.

**After the release**, make the baseline again
(`scripts/measure-baseline.json`), so that it describes the version people
have. On a quiet computer, with that version built from its tag:

```
npm run measure:hidden -- --save
npm run measure:hidden -- --hosts 20000 --folders 200 --parts hosts --save
```

Run both. Saving replaces only the figures it has just measured, so with one
left out, old figures stay under the new date. `NOT SAVED` means that the
computer was not quiet. Commit the file in a pull request. Between releases,
`npm run measure:hidden` alone compares the current build with it, on the same
computer only.

The baseline in the repository was made on 27 December 2026, before the release
after 0.9.0, with the figures of the Hosts view and of the terminals.

### What the maintainer sets by hand (#175)

No workflow or agent can set these; each is the maintainer's, in the
repository's settings or offline:

1. **A required reviewer on the `release` environment** (Settings,
   Environments, release, Required reviewers: the maintainer; "Prevent
   self-review" off, or the maintainer could not approve a run they started).
   Set on 2026-12-27. The jobs that use the environment then wait for an
   approval before they can read a key, so a pushed tag alone cannot sign
   anything. This holds only while the keys are secrets of the environment and
   not of the whole repository.
2. **A ruleset for `v*` tags** (Settings, Rules, Rulesets, New tag ruleset:
   target `v*`; restrict creations, updates and deletions; "Repository admin"
   on the bypass list, which is the maintainer alone). Set on 2026-12-27 as
   "release tags". Nobody else can push a tag that starts a release.
3. **A copy of the updater key away from the daily computer**: a copy is in an
   encrypted vault; that the vault itself is also kept elsewhere is still to
   confirm, in the OWNER TODO of "If the updater key is lost or leaks".
4. **A second copy of the spare key**, kept somewhere else ([The spare update
   key](spare-update-key.md)). The key itself is made and built into the app.
5. **The signing key of the Linux packages, and GitHub Pages** for their
   repositories: the steps are in [Signed Linux
   packages](linux-repositories.md#turn-it-on) (#174).
6. **Two rulesets for `main`** (Settings, Rules, Rulesets; #490). GitHub
   applies both to every merge:
   - "main": a pull request with one approval, and "Require review from Code
     Owners", which makes it the maintainer's (`.github/CODEOWNERS`). "Dismiss
     stale pull request approvals when new commits are pushed" is on, or code
     added after the approval would go in with it. GitHub lets nobody approve
     their own pull request, so the repository admin is on its bypass list, for
     pull requests only. Give write access only to people you trust. A pull
     request can change `ci.yml` and so its own checks: read such changes
     closely before you approve them.
   - "main checks", with nobody on the bypass list: the status checks
     `Check (ubuntu-24.04)`, `Check (ubuntu-24.04-arm)`,
     `Check (windows-latest)`, `Check (windows-11-arm)` and
     `Smoke test (Windows)`. Not even the maintainer can merge while one is
     red.

   Whoever renames one of these checks in `.github/workflows/ci.yml` changes
   the ruleset too, or every pull request waits for a check that never comes.
   If GitHub itself is at fault, the maintainer can set "main checks" to
   Disabled, merge, and set it back.

### The Rust toolchain

`rust-toolchain.toml` names the Rust every build uses: CI, the release
workflow and your own computer (rustup installs it the first time `cargo`
runs in the tree). To move to a newer Rust, raise `channel` there in a pull
request of its own; CI then checks the tree with it, and the next release
is built with exactly the Rust CI passed. `rust-version` in `Cargo.toml` is
the oldest Rust the code builds with, a separate thing.

### Review of every pull request before it merges

Each pull request gets this before a squash merge. The verdict goes in a
comment on the pull request.

- **A fresh reviewer**, given the issue and the diff and not the author's
  reasoning. The reviewer checks the [rules every change keeps](rules.md) and
  the rules for pull requests in `CONTRIBUTING.md`. Blocking findings go back
  to the implementer and are reviewed again after the fix. For a `security`
  issue the reviewer also writes a test of their own that tries to break the
  fix, and says what happened.
- **Mechanical checks from a clean clone**, with the Rust of
  `rust-toolchain.toml` (rustup installs it on the first `cargo` there):
  `npm run format:check`, `npm run docs:check`,
  `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo nextest run --workspace`, `npm run lint`, and `npm run test:python` when
  `python/` or `crates/cli/` changed. CI must be green on Ubuntu and Windows.
- **For a bug**, revert the fix and see the new test fail; then restore it.
- **The device checks the change calls for**: the smoke test
  (`npm run app:build && npm run smoke:hidden`) for any change to `src/` or
  `src-tauri/`; the lab suite (`npm run test:lab`) for changes to
  `session/`, `job/`, `files/` or the platform definitions; the lrzsz test
  for modem code.
- **Docs in step with the change**: the user guide,
  `docs/guide/interface.md` when a feature moves, and a changelog fragment
  (`changelog.d/`, see its README).
- **Green CI** before the squash merge, and the maintainer's approval for a
  pull request from anyone else. A pull request that changes only
  documentation (`scripts/docs-only.mjs` says what counts) gets the checks of
  the documents alone, under the same names.
- **A flaky test** is re-run on its own and the failure recorded in the
  pull request. It is never skipped, ignored or quarantined to get a merge.

## PyPI and winget

`.github/workflows/distribute.yml` puts a published release on PyPI (the
Python bridge's wheel, as `enodix`), in winget (the installer, as
`ssosa-dev-net.enodix`; the ID never changes) and, once their key exists, the
Linux packages in the apt and dnf repositories ([Signed Linux
packages](linux-repositories.md)). The Release workflow does
not start it: you run it once the pre-release has been promoted, so that
nothing reaches PyPI or winget before the release gate is met. It builds nothing: it
downloads the release's portable zip and `SHA256SUMS.txt`, checks the one
against the other and takes the bridge's wheel out of the zip, so PyPI gets the same
bytes as the app ships. For winget, Komac (pinned, with its SHA-256) writes
the new version's manifest from the previous one; the job checks that the
manifest names the installer's SHA-256 from `SHA256SUMS.txt` and only then
opens the pull request on `microsoft/winget-pkgs`. Komac is given every
installer the release has (x64 and, from the first release built for it,
ARM64) and the job checks the manifest names each one's SHA-256.

To run it (after promoting, a failed run, or a release made from your
computer):
Actions, Distribute, Run workflow, from `main`, with the version without
the `v`. Each part can be left out. Running it again is safe: PyPI skips a
version it already has, and Komac stops if a pull request for the version
is open.

The first enodix package, 0.10.1, was accepted into the community repository
on 31 December 2026
([microsoft/winget-pkgs#487613](https://github.com/microsoft/winget-pkgs/pull/487613)).
Its default-locale manifest includes the product's public privacy URL,
`https://github.com/ssosa-dev-net/enodix/blob/main/docs/trust.md`.

The winget job still has its pre-acceptance check: it looks for
`manifests/s/ssosa-dev-net/enodix/` in `microsoft/winget-pkgs`. If it finds
nothing it ends green with a notice (and the same text in the run's
summary), without Komac. It takes that 404 as "not there yet" only after
the same path rule finds
`manifests/m/Microsoft/WindowsTerminal/`: if the rule or the repository
changed, or GitHub refuses that check (a 403 or a rate limit), the job
fails instead of staying green for ever. Any other answer from GitHub fails
it too, and so does no answer: each request waits at most 30 seconds and is
tried three times in all, with a short pause between tries. With the first
manifest merged, future versions can use the Komac update path. Removing the
now-unneeded green-on-missing-package branch is tracked in
[#364](https://github.com/ssosa-dev-net/enodix/issues/364); it has not been
removed yet.

Merging a pull request and publishing it to the WinGet source are separate
steps. After each merge, look for the publication confirmation on the pull
request, or refresh the source and check the version from Windows (here,
0.10.1):

```powershell
winget source update --name winget
winget show --id ssosa-dev-net.enodix --exact --source winget --version 0.10.1
```

Do not claim catalog availability until publishing is confirmed. If a
release has not reached the catalog, the GitHub release remains available.

PyPI refuses a wheel whose metadata it does not accept, most often a
classifier not on <https://pypi.org/classifiers/> (`scripts/build-wheel.mjs`
lists them). The wheel of 0.7.0 and earlier has one, so those versions are
not on PyPI.

### Once, before the first distribution

- **PyPI**: an account on pypi.org with two-factor authentication. Under
  Your account, Publishing, add a pending publisher: project `enodix`,
  owner `ssosa-dev-net`, repository `enodix`, workflow `distribute.yml`,
  environment `pypi`. The first upload creates the project. Until then the
  name is not reserved: someone else could still register it.
- **winget**: the first version was submitted by hand (Komac can only
  update a package that is already there) through the pull request linked
  above, with three manifests under
  `manifests/s/ssosa-dev-net/enodix/<version>/`, from a fork of that
  repository under the maintainer's account, which Komac reuses.
  Microsoft's contributor licence agreement was accepted for that
  submission. The workflow needs a classic personal access token of the
  same account with the `public_repo` scope only, as the secret `WINGET_TOKEN` of the
  `winget` environment. It can push to every public repository of the
  account, enodix included: give it an expiry date, and replace it when it
  expires (the winget job then fails with a 401).

  ```powershell
  gh secret set WINGET_TOKEN --env winget --repo ssosa-dev-net/enodix
  ```

- **The environments** `pypi` and `winget` (Settings, Environments), each
  limited, like `release`, to the `main` branch and `v*` tags.

## Each release

1. Set the version in `Cargo.toml` (`[workspace.package] version`) and
   `package.json` (the script refuses if they differ), and `enodix-core`'s
   line in `fuzz/Cargo.lock`. Versions are semver;
   the app offers only a higher version than its own. In the changelog,
   run `node scripts/changelog.mjs release <version>`: it writes the
   fragments of `changelog.d/` under a new version heading in `CHANGELOG.md`
   (sections in a fixed order, entries by issue number) and deletes them;
   read the result (the gate refuses a tag while fragments are left). Between releases nobody edits `CHANGELOG.md`.
   Renew the list of MAC vendors the app ships: `npm run mac-vendors`
   downloads it from the IEEE and writes `crates/core/data/mac-vendors.txt`
   with its date (`node scripts/mac-vendors.mjs age` says how old it is, and
   fails after 60 days).
   Renew the templates that make tables of command output:
   `npm run ntc-templates update` replaces the files of
   `crates/core/data/ntc-templates` with the newest of ntc-templates, unchanged,
   and compares what the app makes of each of their samples with what Google's
   own TextFSM makes of it (needs git, the network and Python 3.10+). A sample
   that differs is a fault of `crates/core/src/tables`, not of the template.
   Read `docs/trust.md` against the code of this version and correct what
   changed, since it says of itself that it was checked against the source
   code of the version it ships with.
2. `npm run check`, `npm run test:python` (the Python bridge: needs Python
   3.10+ and, the first time, the network for Nornir), and
   the smoke test passing in CI on the commit to tag (the "Smoke test
   (Windows)" job; the release gate needs CI, smoke job included, green on the tagged commit;
   repeat it locally with `npm run app:build && npm run smoke:hidden` if a
   step failed there). The Dependencies workflow must be
   green, and each advisory `deny.toml` ignores looked at again: drop the
   ones a dependency update has fixed (`cargo deny check` then reports an
   ignore that matches nothing).
3. Build the Windows files, in a shell where the key is set (PowerShell shown):

   ```powershell
   $env:TAURI_SIGNING_PRIVATE_KEY = "$env:USERPROFILE\.enodix-release\enodix-updater.key"
   $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = "<from the password manager>"
   $env:ENODIX_UPDATE_ENDPOINT = "https://<host>/<owner>/enodix/releases/latest/download/latest.json"
   $env:ENODIX_RELEASE_URL = "https://<host>/<owner>/enodix/releases/download/v<version>/"
   $env:ENODIX_RELEASE_PAGE = "https://<host>/<owner>/enodix/releases/tag/v<version>"   # optional
   $env:ENODIX_RELEASE_NOTES = "Serial break works on FTDI adapters."                 # optional
   npm run release
   ```

   `ENODIX_UPDATE_ENDPOINT` is built into the app: keep it the same for
   every release. `ENODIX_RELEASE_URL` is where this release's files will
   be downloadable; `latest.json` points the updater at the installer there.
   The first build downloads NSIS into Tauri's cache.

   Then the Linux packages, in the same shell (only
   `ENODIX_UPDATE_ENDPOINT` is used; no key). Build both from the same
   commit: the folder keeps the other platform's files, and a failed build
   leaves the other platform's files there.

   ```powershell
   npm run release:linux
   ```

   It copies the working tree into WSL (`~/enodix-linux-check`, see
   `docs/dev/linux.md` for the packages the distribution needs), runs
   `npm ci` and `npm run release` there and copies the .deb, .rpm and
   .AppImage into `target/dist/<version>/`. On a Linux machine, run
   `npm run release` there instead. The first build downloads the AppImage
   tools into Tauri's cache.

4. Check the installer, on a Windows computer where enodix is not
   installed for your user (the script stops otherwise), with the previous
   release's installer:

   ```
   npm run test:installer -- -Old <folder>\enodix_<previous>_x64-setup.exe
   ```

   `scripts/check-installer.ps1` installs the previous release, upgrades it
   to this one while the installed `enodix-cli.exe` runs, uninstalls
   (again with it running), installs this one fresh and uninstalls it, and
   upgrades a copy in another folder in passive mode, all silently or
   passively. After each step it lists the install folder, the uninstall
   entry, the vendor registry keys, the shortcuts and the version details,
   then puts the computer back. Check that each upgrade leaves the two wheels of its version,
   `LICENSE`, `THIRD-PARTY-NOTICES.txt` and the new `enodix-cli.exe`, that the running one was
   closed (Windows takes about 30 seconds to end it), that each uninstall
   leaves no install folder, entry or shortcut, and that the last lines say
   the data folders are as they were. It never
   starts the app and never ticks the data box: the wizard's pages, the box
   and the updater's own install are not exercised. Paste its output into
   the release's ticket.

   Then the install-and-run check, on a clean Windows: in Windows Sandbox
   (the feature turned on once), with
   nothing of yours at risk:

   ```
   npm run test:installer:sandbox -- --old <folder>\enodix_<previous>_x64-setup.exe
   ```

   It runs the check above inside the sandbox. Then it installs the
   previous release, starts it once, puts config backups, job results and
   a Python environment where versions up to 0.4.1 kept them (the roaming
   data folder), installs this release over it and starts it: every file
   must then be in the local data folder, the same bytes, and gone from
   the roaming one, the settings must still be there, and a second start
   must change nothing (#128). A previous release from 0.9.0 on already
   keeps everything in its place, so there the files are put where that
   release keeps them, and none may move or change: to check the move too,
   run it once more with `enodix_0.8.1_x64-setup.exe`. Then it installs this release,
   starts the app and waits for its window, puts two saved logins of the
   app's and one of another program in Credential Manager, upgrades over
   itself in passive mode as the updater would, and uninstalls through the
   uninstaller's window with "Delete the application data" ticked. It
   fails if anything of the app's is left: the install folder, the
   uninstall entry, the vendor key, shortcuts, the data folders or the
   app's Credential Manager entries (the other program's must stay). The
   log is printed and kept in `target/sandbox/installer-<time>/out/`. Its
   window is on a desktop of its own; it takes about two minutes. Paste its
   output into the release's ticket too.

   Both checks run the x64 installer only. The ARM64 installer is built and
   signed the same way, but no check installs it: on a Windows on ARM
   computer, install it once by hand before promoting, and say on the
   ticket whether that was done.

5. Publish by hand: create the release (tag `v<version>`) **as a
   pre-release**, promoted only as "The release gate" says, upload every file
   from `target/dist/<version>/`, and paste the version's section of
   `CHANGELOG.md` and `SHA256SUMS.txt` into the release notes. Make `latest.json` reachable at `ENODIX_UPDATE_ENDPOINT` **last**,
   once the installer can be downloaded.
   A release published this way has no attestations (only the release
   workflow can make them) and no bills of materials unless you write them
   with the commands of the workflow's `sbom` job; say so in its notes.

6. Check: an installed copy of the previous version shows the notice
   (**Check now** in Settings), and installing works. On Linux, install
   the .deb in WSL and run `npm run test:linux-desktop` (also with
   `--backend x11` and `--app <the AppImage>`), then with
   `--desktop gnome`, and `npm run test:linux-fedora`. Write the version
   checked into the README ("Linux desktops") and `docs/dev/linux.md`. Then
   check what they cannot on a real desktop with the list in
   `docs/dev/linux.md`.

7. Make the performance baseline again ([Measuring a
   release](#measuring-a-release)).

8. Clean up, so build output does not pile up (it reached hundreds of
   gigabytes once). Everything published can be downloaded again:
   - in `target/dist/`, keep only the folder of the release just
     published (the next release's installer check needs its
     `setup.exe` as the previous version) and remove the older ones
     and the `stage` folder (the portable zip's staging);
   - remove `target/debug`, `target/release` and `target/sandbox`;
   - in WSL, remove `~/enodix-linux-check/target` and the packages
     the Linux build left there.

The release build replaces `target/release/enodix.exe` with one that
has the updater; run `npm run app:build` again before the smoke test.

## The installer

Tauri generates the NSIS installer; `scripts/release.mjs` adds to it:

- `src-tauri/installer/hooks.nsh` (Tauri's `installerHooks`): a running
  `enodix-cli.exe` is closed like the app before installing or
  uninstalling; installing removes the wheels of other versions (the bridge's and
  pyeapi's) from `python\`, uninstalling every wheel there, then `python\` and the program
  folder if empty; with "Delete the application data" ticked, the
  uninstaller runs `enodix-cli clear-keychain --yes` before removing files. It
  also moves the remembered install folder from the vendor key of releases
  before the publisher was set (below).
- `src-tauri/installer/English.nsh` (`customLanguageFiles`): the
  installer's English text, Tauri's own with the data box's wording
  changed. It replaces Tauri's file whole: after a Tauri update, compare it
  with the `English.nsh` Tauri writes to `target/release/nsis/x64/`.
- `LICENSE` as the licence page and beside the program; the copyright line.
- `THIRD-PARTY-NOTICES.txt` beside the program: every component of other people's the
  build links or bundles, its licence and the licence texts
  (`scripts/third-party-notices.mjs`, run by the release for each platform;
  it fails the release if a component has no licence text).

The publisher, who is also the copyright holder, is set once:
`bundle.publisher` in `src-tauri/tauri.conf.json`. It is the installed entry's
publisher, the programs' company name and the copyright line ("Copyright
(C) 2026 <publisher>", made by `release.mjs` and by `crates/cli/build.rs`).
Tauri also names the installer's vendor registry key after it
(`HKCU\Software\<publisher>\enodix`, where the install folder is
remembered): changing it moves that key. Releases up to 0.4.1 had no
publisher and used `HKCU\Software\enodix`; an upgrade from them takes the
folder over from there in its window and in passive mode, and removes the
old key. A silent upgrade (`/S`) of a copy installed elsewhere than
`%LOCALAPPDATA%\enodix` needs `/D=`.

## How the update check behaves

- Only builds made by the release script have the updater and a release
  server. Development builds (`app:dev`, `app:build`) check nothing.
- At start, if **Check for a new version at start** is on (default), the app
  fetches `latest.json` once (`enodix_core::update`). Off, it makes no
  connection on its own; **Check now** in Settings still works.
- Installed copy: a notice offers **Install and restart**. Nothing is
  downloaded before that click (with open sessions it asks again). The
  Tauri updater then fetches the manifest, refuses anything but the version
  offered, downloads the installer, checks its signature (including the
  signed version, so an old release cannot be passed off as new) and runs
  it in passive mode; the app ends and the installer starts it again.
- A copy counts as installed only when the installer's `uninstall.exe` is
  beside `enodix.exe` and `portable.txt` is not. Every other copy (the
  portable zip, a program copied out of an installation, a development
  build) only announces the version and links to `page`; it never installs,
  so an update never adds a second installation.
- On Linux every copy (package or AppImage) only announces: only Windows
  has an installer the app updates itself with, so there the updater
  plugin is not even loaded.
- `ENODIX_UPDATE_ENDPOINT` set when the app runs overrides the release
  server (the smoke test points it at a local server; owner step 1 at a
  pre-release's `latest.json`). It needs no `--smoke`. Only an `https://`
  address or plain http to this computer is honoured; anything else is
  ignored with a warning on the app's stderr (not shown by a Windows
  release build, which has no console), and the built-in address is
  asked instead (#98). A release build's updater refuses to install over
  http anyway. `ENODIX_CREDENTIAL_STORE` and `ENODIX_WEB_LINKS_TO` are
  honoured only when the app is started with `--smoke`, as the smoke test
  and `measure.mjs` start it.
