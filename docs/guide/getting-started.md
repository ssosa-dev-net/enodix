# Getting started

This page takes you from a fresh install to your first job: a workspace of
hosts, a login saved once, two terminals in split panes, and a snippet run on a
whole folder of devices.

![enodix with two terminals in split panes and the Hosts view on the left](../images/hero-dark.png)

If you have not installed it yet, see [install.md](install.md).

## 1. Open or create a workspace

A workspace is a folder of host files, one YAML file per device, with
sub-folders for sites or roles. Your team can keep it in git. When you start
the app with no workspace open, the welcome view offers two forms:

- **Create a workspace**: choose an empty or new folder (**Browse…**) and
  click **Create**.
- **Open a workspace folder**: choose a folder that already holds host
  files and click **Open**.

Recent workspaces are listed above the forms; click one to reopen it. If you
pick a folder of other things (your Documents folder, by mistake), the app
asks **Make this folder a workspace?** first. Opening writes one small file,
`_workspace.yaml`, into it, and **Cancel** writes nothing.

Later, the workspace's name at the top of the Hosts view opens a menu with
**Switch workspace…** (Ctrl+Shift+O).

## 2. Add your first host

In the Hosts view (the first icon on the rail, Ctrl+Shift+H) click **Add**
and choose **Host…**. Type a **Name** and the **Management address**
and click **Create**. The host appears in the tree. Use **Folder…** from
the same menu to group hosts, for example one folder per site.

You can also write the file yourself. Drop `mad-core-1.yaml` into a folder of
the workspace:

```yaml
name: mad-core-1
address: 198.51.100.11
platform: ios
credential_profile: core-login
environment: production
```

The app watches the folder, so the host shows up as soon as the file is
saved, including after a `git pull`. Select a host and open its details
(Ctrl+Shift+D) to see and edit every setting. Settings set on a folder apply
to all hosts in it unless a host overrides them. See [inventory.md](inventory.md)
for the whole file format.

## 3. Set up a credential profile

Open the Logins view (Ctrl+Shift+L) and click the **+** at its top (**New
credential profile**). Give it a **Profile name** (`core-login`), a **Username**, and
choose **Password**, **Private key** or **SSH agent** under **Log in with**.
Click **Save**.

The first time you save a password, the app asks where your logins should be
kept:

- **This computer's keychain** (Windows Credential Manager, or the Secret
  Service on Linux). There is nothing to type when the app starts, but every
  program that runs as you can read it.
- **The vault…**: one encrypted file. You choose a master password, and type it
  when the app starts and after the vault locks. If you forget it, nobody can
  recover what is in the vault.

It asks once. To change your mind later, open **Settings** (Ctrl+,) and turn
the vault on or off under **Vault and secret managers**; your logins move with it. On a Linux
computer without a keychain the vault is the only choice.

Then tell the host to use it: in its details, set **Credential profile** to
`core-login`. Set it on a folder to cover every host in it.

You can skip this step. A host with no profile asks for its username and
password at each connection, and a host that names a profile you have not
set up asks for it when you connect and saves it. See
[credentials.md](credentials.md).

## 4. Connect

Double-click the host in the tree, or select it and click **Connect** in its
details. The first time you reach a device the app shows its host key; check
the fingerprint with the device, then choose **Trust and remember**. If a
login is needed, answer it, and the session opens in a tab.

Production hosts have a solid red line beside their name, their tab and their
terminal, and pasting into one asks for confirmation. The line at the foot of
the window says where your typing goes.

## 5. Split a pane and connect to a second host

Click **Split right** (or **Split down**) in the pane's buttons. The new pane is
empty; double-click another host in the tree to open it there. Drag tabs
between panes to arrange them. To type into several terminals at once, see
[multi-send.md](multi-send.md).

## 6. Save a snippet and run it on a folder

A snippet is a command, or a few lines, you send often. Open the Snippets
view (Ctrl+Shift+S) and click the **+** at its top (**New snippet**). Give it a **Name**, for example
`show version`, and put the commands in **Text**. Variables such as
`{{address}}` are filled in from the host. Click **Save**.

To send it to the terminal you are looking at, click the snippet in the list.

To run it on many devices at once, right-click a folder in the Hosts view and
choose **Run snippet…**. This opens a job tab: pick the **Snippet** and click
**Next**. You get a list of the hosts it will run on, with any it will skip
and why. Check it, then click **Run on N hosts**. Each host logs in with its own
credential profile over its own session, so your open terminals are not
touched, and the output is kept per device. Production hosts must be ticked
before they are included.

The same menu runs a snippet on a few hosts selected with Ctrl+click. In the job
tab, **Save as job…** keeps the run to repeat later. [jobs.md](jobs.md)
covers results, saved jobs and the rest.

## 7. Make it easy on your eyes

**Settings** (Ctrl+,) opens with what you see all day: the size of the
interface and of the terminal's text, and the theme. There are eight dark and
three light ones, and one of each is in use: the window follows your system
between them, or stays with the one you choose. See
[Themes, for your eyes](interface.md#themes-for-your-eyes).

When you don't know where something is, press **Ctrl+K** and type what you want
to do.

## Where next

- [inventory.md](inventory.md): the host file format, folders, settings that
  inherit, filters, imports from CSV, Nornir and Ansible, SSH config, SecureCRT, MobaXterm and PuTTY files.
- [sessions.md](sessions.md): tabs, jump hosts, session logs, highlighting
  and reconnecting.
- [snippets.md](snippets.md): variables, groups and prompts.
- [multi-send.md](multi-send.md): type into a group of terminals at once.
- [jobs.md](jobs.md): run a snippet or script on many devices, read and
  compare the results.
- [config-backups.md](config-backups.md): back up configurations and
  compare versions.
- [files.md](files.md): upload and download files on a device.
- [credentials.md](credentials.md): profiles, secrets and the vault.
- [Python](../../python/README.md): your inventory and logins for your own
  scripts.
- [interface.md](interface.md): the window layout and the shortcuts.
- [install.md](install.md): installing, updating and uninstalling.
