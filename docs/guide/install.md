# Install, update and uninstall

How to get enodix onto a computer, check what you downloaded, keep it up to
date and take it off again, including the switches an IT team needs for a
silent install. On Windows you can use WinGet once the package is visible
in its source, or download the files from the repository's
[Releases page](https://github.com/ssosa-dev-net/enodix/releases/latest).

## What to download

Each release has these files:

| File                                  | What it is                                                                  |
| ------------------------------------- | --------------------------------------------------------------------------- |
| `enodix_<version>_x64-setup.exe`      | The installer. Installs for your user only; no administrator rights needed. |
| `enodix_<version>_x64-portable.zip`   | The portable copy: unpack it anywhere (a USB stick) and run `enodix.exe`.   |
| `enodix_<version>_arm64-setup.exe`    | The installer for Windows on ARM (ARM64).                                   |
| `enodix_<version>_arm64-portable.zip` | The portable copy for Windows on ARM.                                       |
| `enodix_<version>_amd64.deb`          | Debian and Ubuntu package.                                                  |
| `enodix-<version>-1.x86_64.rpm`       | Fedora, RHEL and openSUSE package.                                          |
| `enodix_<version>_amd64.AppImage`     | One Linux file that runs without installing.                                |
| `enodix_<version>_arm64.deb`          | The Debian and Ubuntu package for ARM64.                                    |
| `enodix-<version>-1.aarch64.rpm`      | The Fedora, RHEL and openSUSE package for ARM64.                            |
| `enodix_<version>_aarch64.AppImage`   | The AppImage for ARM64.                                                     |
| `SHA256SUMS.txt`                      | The SHA-256 checksum of every file, to check a download.                    |
| `latest.json`, `*.sig`                | Used by the app's update check; you do not need them.                       |
| `enodix_<version>_sbom-*.cdx.json`    | The bills of materials: the Rust and npm components of a build (below).     |

On Linux, see [enodix on Linux](linux.md) for what is different there.

## Verify a download

Get what you check against (`SHA256SUMS.txt`, the repository's name) from
the release page itself, not from a copy sent with the download.

**The checksum.** Compare the file's SHA-256 with its line in
`SHA256SUMS.txt`. In PowerShell:

```powershell
Get-FileHash .\enodix_<version>_x64-setup.exe -Algorithm SHA256
```

On Linux, in the folder holding the downloads and `SHA256SUMS.txt`:

```sh
sha256sum --check --ignore-missing SHA256SUMS.txt
```

**Where it was built.** From 0.10.0 on, GitHub keeps a signed
statement (an attestation) for every file of a release, the bills of
materials and `SHA256SUMS.txt` included: that the repository's release
workflow built it on GitHub's own runners, and from which commit. Check one
with the [GitHub CLI](https://cli.github.com/):

```sh
gh attestation verify enodix_<version>_x64-setup.exe --repo ssosa-dev-net/enodix
```

To also require the release workflow and the release's tag:

```sh
gh attestation verify enodix_<version>_x64-setup.exe --repo ssosa-dev-net/enodix \
  --signer-workflow ssosa-dev-net/enodix/.github/workflows/release.yml \
  --source-ref refs/tags/v<version> --deny-self-hosted-runners
```

It prints `Verification succeeded!` and the workflow and commit; anything
else, or a file it has no attestation for, means the file is not the one
the release workflow built. It says nothing about the code itself: it
tells you the file came, unchanged, from that repository's workflow and
that commit.

**What is inside.** Each release carries CycloneDX bills of materials
(JSON): `enodix_<version>_sbom-rust-app_<target>.cdx.json` and
`enodix_<version>_sbom-rust-cli_<target>.cdx.json` list the Rust crates of
the app and of `enodix-cli` for each platform (`x86_64-pc-windows-msvc` is
Windows, `x86_64-unknown-linux-gnu` the Linux packages, and the
`aarch64-` ones the ARM64 builds), with the version and checksum of each; `enodix_<version>_sbom-npm.cdx.json` lists the npm
packages the interface is built from. The one Python library in the
packages, pyeapi, is only in `THIRD-PARTY-NOTICES.txt`. Check a bill of materials like any
other file (both checks above), then give it to a tool that reads
CycloneDX, for example a vulnerability scanner such as Grype
(`grype sbom:enodix_<version>_sbom-rust-app_x86_64-pc-windows-msvc.cdx.json`)
or your organisation's dependency tracker. The bills of materials also
list what is used only to build (build scripts, the interface's build
tools); `THIRD-PARTY-NOTICES.txt`, installed with the program, lists only
what it contains, with the licences.

## Windows

enodix runs on Windows 10 and 11 (64-bit). On a Windows on ARM computer,
take the `arm64` files: they run natively, where the `x64` ones run under
emulation. It needs Microsoft Edge
WebView2, which Windows 11 includes; the installer downloads it when it is
missing.

On a computer with neither WebView2 nor internet access (a Windows Server
jump box, say), install Microsoft's Evergreen Standalone WebView2 runtime
first. The portable copy needs it too: it cannot install WebView2, and
without it the app does not start. When WebView2 is missing or broken, the
app says so in an error window, with what Windows reported, and ends.

Run the installer, or unpack the portable zip and run `enodix.exe`. The
installer puts the program in `%LOCALAPPDATA%\enodix` and adds Start menu
and desktop shortcuts.

On Windows on ARM, the Python environment the app sets up (Settings →
Python) needs **Python 3.12 or newer** when that Python is an ARM64 one:
Netmiko and NAPALM need PyYAML, whose Windows ARM64 builds start at
Python 3.12, and the setup installs only ready-made builds. With an older
ARM64 Python the setup says so before it installs anything. An x64
Python 3.10 still works (it runs under emulation, with x64 builds), and so
does an interpreter of your own, into which the app installs nothing.
Everywhere else, Python 3.10 or newer is enough.

### Install with WinGet

The first enodix version accepted into the WinGet community repository was
0.10.1 ([the merged submission](https://github.com/microsoft/winget-pkgs/pull/487613)).
In PowerShell, check that the package is available, then install it:

```powershell
winget show --id ssosa-dev-net.enodix --exact --source winget
winget install --id ssosa-dev-net.enodix --exact --source winget
```

WinGet selects the applicable x64 or ARM64 installer and checks its SHA-256
against the package manifest. It uses the same per-user installer as the
GitHub release, not the portable copy. The installer is not Authenticode-signed:
the SmartScreen warning and any organisation policy still apply. WinGet
acceptance is not a Microsoft Store listing or a code signature.

If the package is not found, refresh the source:

```powershell
winget source update --name winget
```

Then try `winget show` again. Publishing a merged manifest to the WinGet
catalog can take time; if it is still missing, or a newer release is not
listed yet, use the GitHub release installer instead.

### "Windows protected your PC" (SmartScreen)

The releases are not code-signed yet. The first time you run the installer
or `enodix.exe`, Windows SmartScreen may show a blue "Windows protected
your PC" window saying the app is from an "Unknown publisher". Windows shows
this for any unsigned program; it does not mean a virus was found. To go on:

1. Check the file's SHA-256 checksum against `SHA256SUMS.txt` ([Verify a
   download](#verify-a-download)).
2. Click **More info**, then **Run anyway**.

If the downloaded file is blocked instead (no **Run anyway** button), open
its **Properties**, tick **Unblock** and click **OK**. Your organisation may
not allow unsigned programs at all; ask your IT team in that case.

## Linux

The packages (.deb, .rpm, AppImage) install the same app. [enodix on
Linux](linux.md) says how it differs from the Windows one (logins, updates,
where files are) and how to remove it.

## A data folder of your own (portable installs, separate profiles)

The app keeps its data in your user's folders (listed under
[Uninstall](#uninstall)). Set the environment variable `ENODIX_DATA_DIR` to
a folder before starting the app, and it keeps everything there instead:
settings, the vault, known host keys, approvals, logs, job results, config
backups and the Python environment. Saved logins are in the system's
keychain, not in that folder, unless you [turn the vault
on](credentials.md#turn-the-vault-on) there.

- **A portable install**: unpack the portable zip on a USB stick and start
  it from a small script that sets `ENODIX_DATA_DIR` to a folder beside it,
  so that its data travels with it.
- **Separate profiles**: one folder per customer or per role, each with its
  own known hosts, approvals and vault, started from its own shortcut.

```powershell
$env:ENODIX_DATA_DIR = "$env:USERPROFILE\enodix-data"
& "D:\enodix\enodix.exe"
```

Whoever can write that folder can give the app approvals and trusted host
keys, as for your own data folder: keep it somewhere only you can write. On
Windows the app does not check that: on a second drive, a new folder is
usually open to every user of the computer until you change its permissions.
`enodix-cli`, and the shells and scripts the app starts, use the same
folder.

### What copies on one computer share

The installed app and each copy with a data folder of its own are apart, but
for the workspaces you open in both:

| What                                            | Shared                                         |
| ----------------------------------------------- | ---------------------------------------------- |
| Settings, approvals, known host keys, the vault | No: they are in the data folder                |
| Saved logins (credential profiles and secrets)  | No: each has names of its own in the keychain  |
| Workspaces                                      | Yes, if you open the same workspace folder     |
| The computer's [policy](policy.md)              | Yes                                            |

- **A new data folder starts with no logins.** Set up in it those it needs.
- **The logins stay on the computer** when the data folder is on a USB
  stick: on another computer, set them up again (but see "After an update"
  below), or turn the vault on, which is a file in the data folder and travels
  with it.
- **A copy of a data folder** gets names of its own when you start the app
  with it, and starts with the logins the first one has then. The first one
  has to be where it was at that start, or the app takes the copy for the
  same folder, moved, and both use the same logins. A folder you move keeps
  its logins.
- **To remove the logins of one data folder**, before you delete it, run
  `enodix-cli clear-keychain --yes` with `ENODIX_DATA_DIR` set to it ([The
  headless binary](cli.md#remove-every-saved-login)). Uninstalling enodix
  leaves them. A backup of a data folder that the app was never started with
  has none of its own: just delete it.
- The names follow from the file `keychain-names.json` in the data folder.
  It holds no login. Without it a data folder is a new one, and its logins in
  the keychain are out of its sight. Do not copy it into another data folder
  by itself.

**After an update from 0.9.0 or earlier.** Up to then the installed app and
every such copy shared one set of logins, and turning on the vault in one took
the logins of all into it. The first time a later version starts with a data
folder that was in use before, it copies the logins of the workspaces used
there to the folder's own names. It does so once on each computer you use the
folder on, as each has its own keychain, also on one where you had not used
that folder yet. The installed app keeps its own too, so from then on a
password changed in one is not changed in the other. When you turn the vault
on in such a copy, it asks whether to leave the installed app's logins in the
keychain, or to move them into this vault too.

An earlier version does not know the folder's own names. Used on the same
data folder afterwards, it reads and saves the installed app's logins again.

If an earlier version already moved the installed app's logins into the
vault of a copy, they stay in that vault: set them up in the installed app
again. Or turn that vault off with the earlier version, before you update the
copy: the earlier version puts every login back where the installed app finds
it, which a later one does not.

## Updates

The installed app checks for a new version once when it starts. When one is
out, a notice in the corner says so; nothing is downloaded or installed until
you click **Install and restart** (open sessions are closed, so it asks
first when you have any). **Later** hides the notice until the next start.

The portable copy only tells you a new version exists and links to its
download page; it never replaces itself. Unpack the new zip over the old
folder.

Updates are signed: the app installs only a download signed with the
project's release key, or with its spare key if your version knows one (kept
for the day the release key is lost).

If you prefer to update the installed Windows app with WinGet, run:

```powershell
winget upgrade --id ssosa-dev-net.enodix --exact --source winget
```

That uses the installer for the latest version in the WinGet source, which
may be behind the GitHub release. The app's own update check still works
as described above.

### Turn the update check off

Open **Settings** (the gear at the foot of the rail, or Ctrl+,) and clear
**Check for a new version at start**. With it off, the app makes no network
connection that you did not start (sessions, file transfers, jobs, scripts,
a Python setup you confirmed, **Check now**; web links open in your
browser). The setting is kept per user in the app's data folder
(`preferences.yaml`, key `check_for_updates`).

An administrator can forbid the update check, or require it, for everybody on
a computer: see [below](#a-policy-for-everybody-on-a-computer).

The app sends no telemetry and has no crash reporting. The update check is a
plain request for the release manifest (`latest.json`) and sends nothing
about you, your machine or your inventory (the server sees your address,
as with any connection). [Trust and privacy](../trust.md) lists every
connection the app can make.

## Install and uninstall silently

For deployment scripts, the installer takes these switches (`uninstall.exe`
takes `/S` and `/P`):

| Switch      | What it does                                                                                      |
| ----------- | ------------------------------------------------------------------------------------------------- |
| `/S`        | Silent: no window, no questions. A silent install also makes a desktop shortcut, unless `/NS`.    |
| `/P`        | Passive: shows progress only, asks nothing (the mode updates use). Also makes a desktop shortcut. |
| `/NS`       | No shortcuts: neither the Start menu one nor the desktop one.                                     |
| `/D=<path>` | Installs into `<path>` instead of `%LOCALAPPDATA%\enodix`. It must come last, without quotes.     |

A running enodix or `enodix-cli.exe` is closed without asking in silent
and passive mode. A silent uninstall (`uninstall.exe /S`) never deletes your
data or saved logins. It returns at once, while a copy of it carries on from
the temp folder for a few seconds.

## A policy for everybody on a computer

An administrator can forbid outdated SSH algorithms, forbid or require the
update check, require session logs and say where they go, and require the vault
for saved logins, for everybody who uses the computer. It takes one small file:
`C:\Program Files\enodix policy\policy.yaml` on Windows,
`/etc/enodix/policy.yaml` on Linux. It counts for the installed app, the
portable copy and `enodix-cli` alike. The installer neither writes nor removes
it. [A policy for everybody on a computer](policy.md) says what it can and
cannot hold, and how to check a file before you roll it out.

## Uninstall

Uninstall enodix from **Settings, Apps, Installed apps** (or run
`uninstall.exe` in its folder, `%LOCALAPPDATA%\enodix`). It closes enodix,
and `enodix-cli.exe` if a script is using it, then removes the program
folder (the app, `enodix-cli.exe`, the Python wheel, the licence and the
third-party notices), the Start menu and desktop shortcuts and the entry in
Installed apps. Files you put in the program folder yourself are left there.
It also removes from Task Scheduler the tasks enodix registered for your
[schedules](jobs.md#schedules) (never another user's of the computer),
whether or not you delete your data: they
would start a program that is no longer there. The schedules themselves stay
with your data, so a later install registers them again when it first
starts. An update keeps them as they are, and so does the uninstall the
installer runs when you upgrade with **Uninstall before installing**.
On Linux the package manager removes it ([enodix on Linux](linux.md),
"Remove it").

When WinGet can identify your installed copy, you can also uninstall it
from PowerShell:

```powershell
winget uninstall --id ssosa-dev-net.enodix --exact --source winget
```

Your data stays, so a later install finds it again, unless you tick
**Also delete settings, saved logins and the vault, ...** on the uninstall
page. That deletes:

- `%APPDATA%\dev.enodix.enodix`: settings, the vault, known host keys, the
  list of workspaces and the Python choice;
- `%LOCALAPPDATA%\dev.enodix.enodix`: session logs (unless you chose another
  log folder in Settings, which is never deleted), config backups, kept job
  results, the Python environment and the window's web view data;
- the saved logins (credential profiles and named secrets) in Windows
  Credential Manager, the entries whose names start with
  `dev.enodix.enodix:` or `dev.enodix.enodix.secret:`;
- what is left under the name used up to 0.8.1, `dev.enodix.app`: the
  note in place of each of the two folders above, and its Credential
  Manager entries;
- the registry key `HKCU\Software\Sergio Sosa\enodix`, where the installer
  remembers the program folder.

What always stays: your workspace folders, files you downloaded from
devices, a Python bridge you installed with `pip`, and [data folders of your
own](#a-data-folder-of-your-own-portable-installs-separate-profiles) with
their saved logins (entries whose names start with
`dev.enodix.enodix.data-`). If you uninstalled
without ticking the box, delete the two folders above by hand, and the
Credential Manager entries in **Control Panel, Credential Manager, Windows
Credentials**. Running `enodix-cli clear-keychain --yes` before you
uninstall removes those entries for you (see [The headless
binary](cli.md#remove-every-saved-login)).

## Upgrading from 0.4 or earlier

Config backups, kept job results and the Python environment are large and
only make sense on one computer, so from 0.5.0 they live in the local
folder (`%LOCALAPPDATA%\dev.enodix.app` then, now named
`%LOCALAPPDATA%\dev.enodix.enodix`), not in the roaming `%APPDATA%`, which a
company's roaming profiles copy at every logon. The first start of the new
version moves them there, once, before it shows anything:

- On one drive the move is a rename, done whole or not at all. When the
  roaming folder is on another drive (redirected to a server), the backups
  and results are copied, each file checked, and only then removed from
  the old place. The Python environment is not copied but goes on working
  where it is until you set it up again (Settings, Python), which makes
  it in the local folder and removes the old one.
- A move that is cut short (the computer switched off, a full disk) loses
  nothing: the next start finishes it or starts it again. A move that
  fails leaves the data where it was, and the app uses it there and says
  so in a notice.
- If both folders hold backups or results (an older version was run after
  the move), neither is changed: the app uses the local one and says where
  the other is, so you can look in it and remove it.
- While another copy of enodix runs, a starting copy moves nothing: the
  move waits for a start when it runs alone.

On Linux everything lives in `~/.local/share/dev.enodix.enodix` and nothing moves.

## Upgrading from 0.8 or earlier

Up to 0.8.1 the app kept its data in folders named `dev.enodix.app`
(`%APPDATA%\dev.enodix.app`, `%LOCALAPPDATA%\dev.enodix.app`, on Linux
`~/.local/share/dev.enodix.app`) and its saved logins in Credential Manager
entries named the same way. The first start of the new version moves all
of it to `dev.enodix.enodix`, once, before it shows anything: your settings,
saved logins, vault, trusted host keys, workspaces, logs, job results,
config backups and Python environment. Nothing needs doing on your side.

- Each saved login is written under the new name and read back before the
  old one is deleted; each file is renamed, not copied, and nothing is
  ever written over.
- A move that is cut short is taken up at the next start. One that fails
  (a file held open by another program) is put back: that start uses the
  data where it is, says so in a notice, and the next start tries again.
  While an older copy of enodix runs, nothing moves.
- A data folder that is a link to another drive (a junction) is not
  moved: the app goes on using it there, and its notice says how to move
  it yourself if you want to.
- Each old folder is replaced by a short text file of the same name that
  says where the data went. An older version started afterwards does not
  start again with no settings; use this version or a later one. Delete
  the file once no older version is used (the uninstaller does, with its
  data box ticked).
- If a window or a shell has an old folder open at that moment, the file
  cannot take its place yet, and the app says so. Until its next start
  the old folder stays there, empty: an older version started meanwhile
  would open with no settings. Close what has the folder open and start
  this version again before you run an older one. Nothing is lost either
  way: what an older version writes there is kept beside your data and
  reported.
- If both names hold data (the file was removed and an older version run
  again), neither is changed: the app uses the new one and says where the
  other is.

Scripts and `enodix-cli` find the data under the old name until the app
has moved it, and under the new one afterwards.

### If something looks missing after the upgrade

Nothing is deleted by the move, so it is in one of the two places. Do not
delete either folder before you have looked in it.

1. Read the card **Where your data is** the app shows in a corner at start
   (it comes back at every start while there is something to say): it
   names the folder the app uses and the other one.
2. Close the app. Look in both: `%APPDATA%\dev.enodix.enodix` and
   `%APPDATA%\dev.enodix.app`, `%LOCALAPPDATA%\dev.enodix.enodix` and
   `%LOCALAPPDATA%\dev.enodix.app` (on Linux `~/.local/share/dev.enodix.enodix`
   and `~/.local/share/dev.enodix.app`). The one that is a small text file,
   not a folder, has been moved: open it to see where to.
3. If the old name is still a folder with your files in it, copy what you
   need from it into the new one, while the app is closed. Saved logins
   left under the old name are in Credential Manager, named
   `dev.enodix.app:...`.
4. Start the app again. Once you have what you need, delete the old
   folder (the uninstaller does, with its data box ticked).
