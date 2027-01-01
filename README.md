<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/logo-dark.svg">
    <img src="docs/images/logo-light.svg" alt="enodix" height="64">
  </picture>
</h1>

<p align="center">
  <strong>A terminal for network engineers.</strong><br>
  SSH, telnet, serial and raw TCP sessions to the devices in an inventory you keep as
  plain YAML, with jobs, config backups and file transfers built in.
</p>

<p align="center">
  <a href="https://github.com/ssosa-dev-net/enodix/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/ssosa-dev-net/enodix?include_prereleases&label=release"></a>
  <a href="LICENSE"><img alt="Licence: GPL-3.0" src="https://img.shields.io/badge/licence-GPL--3.0-blue"></a>
  <img alt="Windows and Linux" src="https://img.shields.io/badge/platform-Windows%20%7C%20Linux-lightgrey">
</p>

<p align="center">
  <a href="https://github.com/ssosa-dev-net/enodix/releases/latest"><strong>Download</strong></a> ·
  <a href="docs/guide/getting-started.md"><strong>Getting started</strong></a> ·
  <a href="docs/README.md"><strong>Documentation</strong></a>
</p>

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/images/hero-light.png">
  <img alt="enodix with the Hosts view on the left and two router sessions in split panes" src="docs/images/hero-dark.png">
</picture>

## Why enodix

- **Your inventory is a folder of YAML files.** One file per device, folders
  for sites, settings inherited down the tree. Keep it in git, review changes
  in pull requests, edit it in the app or in any editor. Bring hosts in from
  CSV, Nornir, Ansible, SSH config, SecureCRT, PuTTY, KiTTY or MobaXterm, or
  sync them from NetBox or Nautobot with `enodix-cli`. What other
  clients have and enodix does not is in
  [Coming from another client](docs/guide/coming-from-another-client.md).
- **Built for production networks.** You see at a glance which device your
  typing goes to and whether it is in production. Production devices ask before
  a paste or a multi-send reaches them, and a job lists every host it will
  skip, and why, before it starts.
- **Passwords never land in your files.** Logins live in Windows Credential
  Manager (on Linux, your desktop's keychain) or the app's own encrypted
  vault. Workspace files only name a
  credential profile.
- **Quiet, for long days.** Few buttons, short menus, and one key (Ctrl+K) that
  finds any host and any action. Colour is kept for what needs you.
- **Local, private and free.** No account, no cloud, no telemetry. GPL-3.0,
  with no paid tier. [Where every login is kept and every connection the app
  makes](docs/trust.md) is written down.

## A quick tour

### Sessions, tabs and split panes

Connect from the tree with a double click. Tabs and split panes, jump hosts,
session logs, keyword highlighting and search in the scrollback. Any terminal
can move to a window of its own on a second monitor, still connected.
[Sessions guide](docs/guide/sessions.md)

<img alt="Connecting to a router from the Hosts view" src="docs/images/connect.gif" width="800">

### Your terminal, your way

Eleven themes, dark and light, that colour the whole window: neutral greys for
long days, a warm one with little blue for the night, one with high contrast.
A local shell in a tab beside your devices, your own key bindings, and keys that
send a snippet. Per host or folder: terminal type,
character encoding, automatic reconnect and SSH port forwards.
[Themes and sizes](docs/guide/interface.md#themes-for-your-eyes)

<img alt="The theme cards in Settings, beside a local shell" src="docs/images/preferences.png" width="800">

### Snippets with variables

Save the commands you type every day. Variables like `{{interface}}` are
filled from the host's own fields, or asked for once.
[Snippets guide](docs/guide/snippets.md)

<img alt="The Snippets view and the question for a value the host does not have" src="docs/images/snippet.png" width="800">

### Multi-send

Type once into a group of terminals. A production device asks before it
joins. [Multi-send guide](docs/guide/multi-send.md)

<img alt="Four router sessions receiving the same command" src="docs/images/multi-send.gif" width="800">

### Jobs on a folder, a filter or a few hosts

Run a snippet, a Python script or a file transfer on many devices. Before it
starts you see which hosts will run and which are skipped; afterwards every
device's output can be searched, compared and saved, and the answers to a show
command read as one table.
[Jobs guide](docs/guide/jobs.md)

<img alt="A job's results, one device per row" src="docs/images/job-results.png" width="800">

### Config backups with history

Back up configurations as a job, or each time you log in. Every change is
kept as a version, and any two can be compared.
[Config backups guide](docs/guide/config-backups.md)

<img alt="Two versions of a router's configuration compared" src="docs/images/config-diff.png" width="800">

### Files over SFTP and SCP

A device's files in a tab: upload and download files or whole folders,
synchronise a local folder, resume a cut transfer, edit a text file in place,
rename, delete and set permissions, through its jump hosts, with uploads
checked on the device. One file can go to, or come from, a whole folder of
devices as a job. [Files guide](docs/guide/files.md)

<img alt="The Files tab on a router" src="docs/images/files.png" width="800">

### Credentials

Credential profiles (password, private key or SSH agent, with an optional enable
secret) and named secrets such as API tokens, kept out of your workspace. A
profile can also read its secret from 1Password, Bitwarden, HashiCorp Vault or
`pass` when a login needs it.
[Credentials guide](docs/guide/credentials.md)

### Python and Nornir

Your workspace as a Nornir inventory, with its logins and jump hosts, for your
own Netmiko, scrapli and NAPALM scripts, run from the app or a shell. **Fill
in from devices** reads vendor, model, serial number and OS version with
NAPALM, for you to review. Python is optional.
[Python guide](python/README.md)

## Install

On Windows, enodix 0.10.1 was the first version accepted into the
[WinGet community repository](https://github.com/microsoft/winget-pkgs/pull/487613).
Once the package is visible in the WinGet source, install it from PowerShell:

```powershell
winget install --id ssosa-dev-net.enodix --exact --source winget
```

If WinGet cannot find it, refresh the source with
`winget source update --name winget` and try again, or download the installer
from GitHub. The portable copy and Linux packages are downloads as before.

| You have                   | Download                                                                     |
| -------------------------- | ---------------------------------------------------------------------------- |
| Windows 10 or 11 (64-bit)  | `enodix_<version>_x64-setup.exe`: installs for your user, no admin rights    |
| Windows, nothing installed | `enodix_<version>_x64-portable.zip`: unpack and run `enodix.exe`             |
| Windows 11 on ARM          | `enodix_<version>_arm64-setup.exe`, or `enodix_<version>_arm64-portable.zip` |
| Linux (x86_64)             | `.deb`, `.rpm` or `.AppImage`: supported, see [Linux](docs/guide/linux.md)   |
| Linux on ARM64             | `_arm64.deb`, `.aarch64.rpm` or `_aarch64.AppImage`                          |

Get the files from the [latest release](https://github.com/ssosa-dev-net/enodix/releases/latest).
Releases are not code-signed yet, so Windows SmartScreen may warn the first
time: check the download against `SHA256SUMS.txt`, then choose **More info**,
**Run anyway**. The app checks for updates at start and installs one only
when you say so.

[Install, update and uninstall](docs/guide/install.md) covers checksums,
silent installs, the data folders and removing everything.

## Quick start

1. Open enodix and open a folder as your workspace (an empty one is fine).
2. Add a host with **Add**, **Host…**, or drop a YAML file into the folder:

   ```yaml
   # Europe/Madrid/mad-core-1.yaml
   address: 198.51.100.11
   platform: eos
   environment: production
   credential_profile: northwind-ops
   tags: [core]
   ```

3. Create the credential profile `northwind-ops` in the **Logins** view.
4. Double-click the host to connect.
5. Save a snippet and run it on a folder from the **Jobs** view.

The [Getting started guide](docs/guide/getting-started.md) walks through it
with pictures, and [docs/demo-workspace](docs/demo-workspace) is a small
example network to open and look around.

## Tested platforms

enodix claims support only for these device platforms, each checked by the
project's [containerlab device suite](docs/dev/containerlab.md) at the version
shown. Other platforms may work but have not been tested.

| Platform                              | Version        | SSH | Telnet     | Files                             |
| ------------------------------------- | -------------- | --- | ---------- | --------------------------------- |
| Nokia SR Linux                        | 24.10.1        | yes | not tested | SFTP                              |
| Arista cEOS                           | 4.36.0.1F      | yes | yes        | SFTP                              |
| FRRouting                             | 10.2.1         | yes | not tested | SFTP                              |
| Cisco IOS-XE (CSR 1000v)              | 17.03.08       | yes | not tested | SCP only (`ip scp server enable`) |
| Juniper cJunos Evolved                | 25.4R1.13-EVO  | yes | not tested | SFTP once its server is on; SCP   |
| Old OpenSSH, Dropbear (legacy crypto) | 7.5p1, 2022.83 | yes | not tested | not tested                        |

The first five were checked on 27 November 2026 for login, commands, host keys,
large output, session logs, jobs and config backups with the built-in platform
definition, and file transfers, all through an SSH jump host: 13 of the
suite's 15 checks, with the NAPALM and tunnel-port checks not run. Cisco NX-OS
has not been tested.

Old OpenSSH and Dropbear were checked on 20 December 2026, for connecting only,
through an SSH jump host: nine servers, each limited to one outdated set of
algorithms. Old equipment that only speaks such algorithms is reached with the
[Legacy crypto](docs/guide/legacy-crypto.md) setting. One of the nine offers
only `hmac-md5`, which that setting does not cover: enodix refuses it, and
offers a tab with the system's ssh client instead.

### Linux desktops

The Linux app was driven by a script, on virtual screens:

| Desktop                           | Package        | enodix version       | Checked          |
| --------------------------------- | -------------- | -------------------- | ---------------- |
| XFCE (X11), Ubuntu 24.04          | .deb, AppImage | after 0.9.0 (`main`) | 25 December 2026 |
| GNOME (Wayland), Ubuntu 26.04     | .deb, AppImage | 0.4.1                | 22 November 2026 |
| XFCE (X11), Fedora 45 (container) | .rpm           | after 0.9.0 (`main`) | 25 December 2026 |

The .deb on XFCE is checked again every night. Not checked yet: a computer with a
Linux desktop of its own, and KDE. [enodix on
Linux](docs/guide/linux.md) lists the limits.

## Documentation

- [Getting started](docs/guide/getting-started.md)
- [The inventory](docs/guide/inventory.md), [sessions](docs/guide/sessions.md),
  [snippets](docs/guide/snippets.md), [multi-send](docs/guide/multi-send.md),
  [jobs](docs/guide/jobs.md), [config backups](docs/guide/config-backups.md),
  [configuration checks](docs/guide/config-checks.md),
  [neighbours](docs/guide/neighbours.md), [files](docs/guide/files.md),
  [network tools](docs/guide/network-tools.md), [credentials](docs/guide/credentials.md)
- [Coming from another client](docs/guide/coming-from-another-client.md)
- [The window and shortcuts](docs/guide/interface.md),
  [the headless `enodix-cli`](docs/guide/cli.md),
  [Python and Nornir](python/README.md)
- [Install, update and uninstall](docs/guide/install.md),
  [a policy for everybody on a computer](docs/guide/policy.md)
- [Where enodix keeps your passwords, and what it connects to](docs/trust.md)
- [What changed in each release](CHANGELOG.md) and
  [what comes next](ROADMAP.md)

## Built with AI assistance

enodix is developed with the help of AI tools, mainly Claude. Every change goes
through a pull request, and the automated checks and tests run on Windows and
Linux before it is merged. [CONTRIBUTING.md](CONTRIBUTING.md#ai-tools) says how
the tools are used, how their work is checked and what to do if you use one.

## Contributing

Bug reports, ideas and pull requests are welcome. [CONTRIBUTING.md](CONTRIBUTING.md)
says how to build and test enodix and covers the Contributor Licence
Agreement. Report security problems privately, as [SECURITY.md](SECURITY.md)
describes.

## Licence

enodix is free software under the GNU General Public License, version 3 only
(`GPL-3.0-only`); see [LICENSE](LICENSE). The components it is built from are
listed with their licences in `THIRD-PARTY-NOTICES.txt`, which every installer
and package carries.
