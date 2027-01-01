# enodix documentation

## Using enodix

Start with [Getting started](guide/getting-started.md): install, open a
workspace, add a host and connect, in about ten minutes.

| Guide                                         | What it covers                                                                  |
| --------------------------------------------- | ------------------------------------------------------------------------------- |
| [Install, update and uninstall](guide/install.md) | WinGet, installers, checksums, SmartScreen, updates, silent installs, removing everything |
| [The inventory](guide/inventory.md)           | Workspace folders, host files, inherited settings, tags, filters, platforms    |
| [Coming from another client](guide/coming-from-another-client.md) | What SecureCRT, MobaXterm, PuTTY and Termius have that enodix does not |
| [Sessions](guide/sessions.md)                 | SSH, telnet and serial, tabs and split panes, jump hosts, logs, highlighting   |
| [Snippets](guide/snippets.md)                 | Saved commands, variables and how they are filled                              |
| [Multi-send](guide/multi-send.md)             | Typing into a group of terminals at once                                       |
| [Jobs](guide/jobs.md)                         | Running snippets, scripts and file transfers on many devices                   |
| [Config backups](guide/config-backups.md)     | Backing up configurations, history and comparing versions                      |
| [Configuration checks](guide/config-checks.md) | Your own rules for what configurations must have, checked on the backups       |
| [Neighbours](guide/neighbours.md)             | What is connected to which port (LLDP and CDP), adding missing devices as hosts |
| [Files](guide/files.md)                       | SFTP and SCP, the Files tab, sending a file to many devices                    |
| [Credentials](guide/credentials.md)           | Credential profiles, named secrets, the vault and Windows Credential Manager   |
| [Legacy crypto](guide/legacy-crypto.md)       | Reaching old devices that only speak outdated SSH algorithms                    |
| [A policy for everybody on a computer](guide/policy.md) | What an administrator can decide for all users, and where the file goes |
| [The window and shortcuts](guide/interface.md) | A map of the window, menus and the palette, themes, keyboard shortcuts|
| [The headless `enodix-cli`](guide/cli.md)     | Running jobs and backups from a shell or a scheduler, NetBox sync              |
| [Linux](guide/linux.md)                       | The Linux packages and what is known about them                                |
| [Python and Nornir](../python/README.md)      | Your workspace as a Nornir inventory, scripts, Fill in from devices            |

[Where enodix keeps your passwords, and what it connects to](trust.md) lists
every place a login is stored and every connection the app makes.

[demo-workspace](demo-workspace) is a small example network to open in enodix
and look around. The screenshots in these pages come from it.

## Working on enodix

[CONTRIBUTING.md](../CONTRIBUTING.md) says how to build and test enodix and
how pull requests are reviewed. The first page below is for everyone
who changes the code, the others are for maintainers:

- [Rules every change keeps](dev/rules.md): what must stay true in the code,
  whatever a pull request changes.
- [The containerlab device suite](dev/containerlab.md): the real-device tests
  behind the tested platforms list.
- [Linux checks](dev/linux.md): how the Linux packages are built and checked.
- [Making a release](dev/releasing.md): what a release contains, the
  updater key and publishing with GitHub Actions.
- [The spare update key](dev/spare-update-key.md): the second key installed
  copies can trust, how to make it and when to use it.
- [Signed Linux packages, and the apt and dnf repositories](dev/linux-repositories.md):
  how to turn them on, and what to do when the key is lost.
- [Tunnels that log in for a script](dev/legacy-login.md): how scripts reach
  devices with outdated algorithms, and what each part protects.
- [For an outside security reviewer](dev/security-review.md): who is trusted
  with what, where to look first, and what is known already.
