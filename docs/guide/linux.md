# enodix on Linux

The same app runs on Linux, packaged as a .deb, an .rpm and an AppImage.
Linux is a supported platform. This page says how it differs from the Windows
one, where things are, and what the support rests on.
For installing, see [Install, update and uninstall](install.md).

## Support

Every pull request runs the full check (`npm run check`: format, clippy,
svelte-check and every Rust test) and the Python bridge tests on
`ubuntu-24.04` and on `ubuntu-24.04-arm` (ARM64), beside Windows. The
ARM64 packages are built by the release workflow on `ubuntu-22.04-arm`;
the desktop app itself has been run on x86_64 only. Beyond that:

- **Every night**, on `ubuntu-24.04`: the .deb is built and installed, and
  the app is driven in an XFCE session on a virtual screen
  (`npm run test:linux-desktop`): SSH, telnet and serial sessions, the vault,
  a Python script, the window's frame, light and dark.
- **An Ubuntu 24.04 cloud container**, 25 December 2026, with a build after
  0.9.0: the same check in XFCE, on the .deb, the AppImage and, in a Fedora 45
  container, the .rpm.
- **WSL**, November 2026, with 0.4.1: `npm run test:linux`; the desktop check in
  XFCE and GNOME sessions; the .rpm in a Fedora container.
- **An Ubuntu 24.04 cloud container**, 26 November 2026: the core's and the
  headless binary's tests (1,367 passed, none failed, 24 ignored), and the
  interface type-checks and builds. The desktop shell was not built or run
  in that run.

## Install

- **Debian and Ubuntu**: `sudo apt install ./enodix_<version>_amd64.deb`
- **Fedora, RHEL and openSUSE**: install the .rpm with your package
  manager, for example `sudo dnf install ./enodix-<version>-1.x86_64.rpm`.
- **AppImage**: `chmod +x` the file, then run it. Nothing is installed.

On an ARM64 Linux system, take the ARM64 files instead: `enodix_<version>_arm64.deb`,
`enodix-<version>-1.aarch64.rpm` or `enodix_<version>_aarch64.AppImage`.

The app appears in the application menu with its icon.

## How it differs from Windows

- **Logins.** Without the vault, profiles and secrets go into your
  desktop's keychain, the **Secret Service** (GNOME Keyring, or KWallet),
  where Seahorse ("Passwords and Keys") lists them. Where no Secret Service
  answers (a headless or SSH session, WSL, a desktop without a keyring),
  the Credentials view says so and why, and the app's own encrypted vault is
  the only store: until it is turned on the app lists no profiles, saving a
  profile explains that and offers to turn the vault on (the profile you
  typed is then saved into it), and turning the vault off is refused, since
  there is no other store to move the profiles to. `enodix-cli` finds the
  keychain the same way, and says why when it finds none. A keyring that
  starts after the app (a desktop still logging in) is found without a
  restart: the app looks again when the Credentials view opens, and when a
  login is next needed, at most every half minute.
- **Files only you can read.** The data folder is yours alone (0700), and
  session logs, job results, config versions and the known host keys are
  created readable by you alone (0600), whatever your umask. The first
  start after an upgrade tightens what an older version left, once
  ([how](../trust.md#files-only-you-can-read)). A data folder you made a
  link to elsewhere is not changed through the link: if the folder it
  points to is not yours alone, a notice at start says so (`chmod 700` that
  folder).
- **The system ssh tab** keeps the host keys it gives the client in a
  folder of yours alone, in your runtime folder (`$XDG_RUNTIME_DIR`), else
  in your cache folder (`$XDG_CACHE_HOME`, else `~/.cache`); never in the shared `/tmp`. The client is the `ssh` found
  in a folder of your `PATH` (never one in the current folder): without
  OpenSSH's client installed, the tab says so.
- **Updates.** The update check only announces a new version, with a link
  to its page; it never installs. Packages are updated with the package
  manager, and the notice of a copy installed from the .deb or the .rpm
  says so. An AppImage is updated by downloading the new one, and its
  notice says it is a portable copy.
- **SSH agent.** Agent profiles use the agent that `SSH_AUTH_SOCK` names;
  there is no default otherwise. Start the app from a session where it is
  set.
- **Serial ports** are the system's (`/dev/ttyUSB0`, `/dev/ttyS0`, ...).
  Opening one usually needs your user in the `dialout` group. Only a
  terminal device under `/dev/tty*`, `/dev/cu*`, `/dev/pts/` or
  `/dev/serial/` is opened, but not `/dev/tty`, a virtual console such as
  `/dev/tty1` or `/dev/pts/ptmx`, and a name is at most 256 bytes (see the
  serial settings in the inventory guide); a Bluetooth `/dev/rfcomm0` is not, for now.
- **Ping** needs the kernel's ping sockets, which most distributions allow
  for every user. Where they are not allowed, the
  [Network tools](network-tools.md#on-linux) tab says so and names the
  setting; traceroute works either way.
- **Light and dark.** With the theme on "system", the .deb and the .rpm
  follow the desktop's light and dark switch while they run. The AppImage
  picks Adwaita light or dark when it starts, from the desktop's colour
  scheme (GNOME, and desktops that announce one through the desktop portal)
  or its style (XFCE's Appearance, `Adwaita-dark`, or any style whose name
  ends in `-dark`). GNOME's colour scheme switched while it runs is
  followed; a style switched while it runs (XFCE) is not: restart the
  AppImage. Set `APPIMAGE_GTK_THEME=Adwaita:dark` (or `:light`) before
  starting it to override both.

## Where things are

The packages install:

- `/usr/bin/enodix` and `/usr/bin/enodix-cli` (on the `PATH`, where the
  Python bridge finds it);
- the Python wheel in `/usr/lib/enodix/python/`;
- the licence (the GPL) as `/usr/share/doc/enodix/copyright` (.deb) or
  `/usr/share/licenses/enodix/LICENSE` (.rpm, and inside the AppImage),
  with the third-party notices beside it as `THIRD-PARTY-NOTICES.txt`.

Settings, the vault, known hosts, logs, job results, config backups and the
Python environment all live in one folder, `~/.local/share/dev.enodix.enodix`
(`$XDG_DATA_HOME`).
Up to 0.8.1 it was `~/.local/share/dev.enodix.app`: the first start of a
later version moves what is in it, keeping its permissions, and leaves a
short text file of that name saying where it went ([Upgrading from 0.8 or
earlier](install.md#upgrading-from-08-or-earlier)).

The AppImage carries the binary and the wheel inside it, so scripts run
outside the app need `ENODIX_CLI` set (see [Python and
Nornir](../../python/README.md)).

## Remove it

Remove the package with the package manager:

- `sudo apt remove enodix` (or `sudo dpkg --purge enodix`) for the .deb;
- `sudo dnf remove enodix` (or `sudo rpm -e enodix`) for the .rpm.

That takes away the program, `enodix-cli`, the wheel, the licence, the
notices and the menu entry. For the AppImage, delete the file.

Your data stays in `~/.local/share/dev.enodix.enodix` either way, so a later
install finds it. Delete that folder to remove settings, the vault, known
hosts, logs, job results, config backups and the Python environment too.
Delete the file `~/.local/share/dev.enodix.app` too, if an upgrade from
0.8 or earlier left it.
Saved logins in the Secret Service stay too: run `enodix-cli clear-keychain
--yes` in your desktop session before you remove the package to delete them
(or delete the `dev.enodix.enodix` items in Seahorse). Those of a [data folder
of your
own](install.md#a-data-folder-of-your-own-portable-installs-separate-profiles)
have names of their own (`dev.enodix.enodix.data-<id>`): run it with
`ENODIX_DATA_DIR` set to that folder too.

A package cannot reach the systemd timers each user's enodix registered for
their [schedules](jobs.md#schedules): they live in that user's
`~/.config/systemd/user`, and removing the package leaves them, starting an
`enodix-cli` that is no longer there (each run fails in the journal). Run
`enodix-cli unregister-schedules --yes` as each user who set schedules,
before you remove the package, to remove them. Afterwards, by hand:
`systemctl --user disable --now 'enodix-schedule-*.timer'`, then delete
`~/.config/systemd/user/enodix-schedule-*` and run `systemctl --user
daemon-reload`.

## Limits

What has not been tried, on a supported platform:

- a Linux desktop that is not WSL;
- a USB serial adapter;
- KDE and high-DPI scaling;
- a native GPU driver;
- SELinux on a real Fedora.
