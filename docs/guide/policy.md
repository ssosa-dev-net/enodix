# A policy for everybody on a computer

An administrator can decide some settings of enodix for everybody who uses a
computer, with a file that only an administrator can write. Nobody needs one:
without the file, enodix works as it always has.

```yaml
legacy_crypto: forbidden
update_check: forbidden # or: required
```

## What a policy can and cannot hold

**It holds** a user without administrator rights who uses the enodix the
organisation installed: in the window, with `enodix-cli`, in jobs, in schedules
and through the Python bridge. It holds against a workspace somebody else wrote
(a shared repository that turns Legacy crypto on, say) and against another data
folder set with `ENODIX_DATA_DIR`. So it is good against accidents and for
keeping computers alike, and it gives an auditor an answer.

**It does not hold** someone who sets out to get round it. It is not a security
boundary:

| Way round                                                                                                      | Why the policy cannot stop it                                                                                                                                                                 |
| -------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Another program: `ssh`, PuTTY, a local shell tab, a Python script                                              | enodix has no say over other programs. A script job runs as the user and can connect by itself (see [Python scripts](#python-scripts)).                                                                                               |
| An older enodix                                                                                                | Versions before this one do not know about policies.                                                                                                                                          |
| A changed enodix                                                                                               | The source is public. The Windows installer installs for one user and needs no administrator, and there is a portable zip and an AppImage, so users can replace the program they run.         |
| A debugger, or a program that starts enodix with fewer rights than the user has, so that it cannot read the file | The program runs as the user, who can change it while it runs.                                                                                                                                 |
| Linux: a mount namespace (`unshare`, `bwrap`), a container, or WSL                                             | There, `/etc` is another `/etc`. In WSL the user is usually root.                                                                                                                             |
| Another computer, or a user who is an administrator                                                            | The policy counts for one computer, and an administrator can write it.                                                                                                                        |

On Windows, a program can give a drive letter such as `C:` another meaning for
one sign-in. enodix therefore asks for the computer's own drive. That has not
been tried out against such a change yet.

**What to add** when you need more:

- On Windows, install the program where users cannot write, and allow programs
  only from there (AppLocker or App Control). The releases are not code-signed
  yet, so only rules by path or by hash are possible, not by publisher.
- On Linux, install the .deb or .rpm, and use `noexec` on home folders or
  `fapolicyd`.
- Everywhere, put the rule where it can be enforced: outdated algorithms are
  best turned off on the device.

## Where the file is

| System  | The policy file                              |
| ------- | -------------------------------------------- |
| Windows | `C:\Program Files\enodix policy\policy.yaml` |
| Linux   | `/etc/enodix/policy.yaml`                    |

The place cannot be changed. On Windows it is the computer's own Program Files
folder, as Windows says it, whatever the environment variables say. The
AppImage reads the same file as the packages.

On Windows, in a PowerShell run as an administrator:

```powershell
New-Item -ItemType Directory -Force "C:\Program Files\enodix policy"
Copy-Item .\policy.yaml "C:\Program Files\enodix policy\policy.yaml"
```

Copy the file, do not move it: a moved file can keep the rights it had where it
was.

On Linux:

```sh
sudo install -d -m 755 /etc/enodix
sudo install -m 644 policy.yaml /etc/enodix/policy.yaml
```

Put the file itself there, not a link to a network share or another drive. When
the network is away, an enodix that starts cannot read a linked file and applies
no rules. It only shows a notice.

### Who may write it

Everybody must be able to read the file, and only administrators may be able to
change it.

- **Windows:** enodix looks at the file, at its folder and, where one of them is
  a link, at the folder it leads to. Neither the person who runs enodix nor a
  group everybody is in (Users, Everyone, Authenticated Users, Interactive,
  Domain Users) may be able to change them. The folders above are not looked at.
  Another account that can, such as a group of server administrators, is normal:
  Preferences and `enodix-cli policy` list it, and nothing else happens.
- **Linux:** the file and every folder above it, up to `/`, must belong to root,
  and nobody else may be able to write them. The same goes for the folders a
  link leads through.

A file that others can change still counts: its rules are applied, and a notice
says who can change it.

## The settings

Write one setting on each line, as `key: word`.

| Key             | It can be                          | What it does                                                                                                                                                                                                                                                    | What it does not cover                                                                                                                                                                                  |
| --------------- | ---------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `legacy_crypto` | `forbidden`, `allowed`             | Every SSH connection of enodix, to a device or to a jump host, uses modern algorithms only, whatever a workspace says: sessions, files, jobs, tunnels and forwards. The tab with [the system's ssh](legacy-crypto.md#reaching-a-device-the-switch-cannot) is closed too. | RSA login keys (below). Telnet and raw TCP, which are not encrypted at all. A script that connects by itself.                                                                                            |
| `update_check`  | `forbidden`, `required`, `allowed` | `forbidden`: enodix does not look for a newer version, not even with **Check now**, and installs none. `required`: it looks for one each time it starts, and nobody can turn that off. It installs nothing by itself.                                              | A version that a user, the system's package manager or your software distribution installs.                                                                                                             |

`allowed` leaves the setting to the user, the same as leaving the line out.

**RSA login keys** may still sign with SHA-1 on an old server that does not
offer SHA-2, also while outdated algorithms are forbidden. A coming release will
refuse those logins under this rule; until then a session warns about each
([RSA login keys](legacy-crypto.md#rsa-login-keys)). Use Ed25519 or ECDSA login
keys to rule SHA-1 out now and to be ready for the change.

### Python scripts

Where `legacy_crypto` is `forbidden`, the enodix package for Python tells
Paramiko, Netmiko and the NAPALM drivers that go through Netmiko (`ios`,
`nxos_ssh`, `iosxr`) to leave the outdated algorithms out, for scripts that use its Nornir inventory and for **Fill in
from devices** (there for `eos` too). NAPALM gets it only for the hosts whose
login the inventory gives NAPALM; a script that gives NAPALM a login of its own
adds it itself. That keeps an ordinary script to the rule by itself. It does
not stop a script that connects in another way or takes the option out again,
and it does not cover scrapli or NAPALM's other drivers
([Devices that need outdated algorithms](../../python/README.md#devices-that-need-outdated-algorithms)).

## Check a file before you roll it out

```sh
enodix-cli policy check policy.yaml
```

It reads a file anywhere, says what it decides and names each mistake with its
line. The exit status is 0 when the file is in order and 1 when it is not. It is
stricter than enodix itself: a setting it does not know is a mistake here. It
does not check who can change the file.

On a computer that has the policy, `enodix-cli policy` shows what is in force,
and `enodix-cli policy --json` gives the same to an inventory tool. The exit
status is 1 when the policy there is not applied as it should be
([The headless binary](cli.md#see-the-policy-of-the-computer)).

## When a change counts

enodix reads the file when it starts and once a minute while it runs. A new rule
holds within a minute. A rule taken out of the file stops within a minute and
five seconds: enodix looks twice, so that a file being replaced is not taken for
no policy.

A rule holds from the next connection. Sessions, transfers and jobs that are
already connected go on.

To end the policy, remove its folder and not only the file. While the folder is
there without a file, enodix looks twice each time it starts, and every
`enodix-cli` command takes half a second longer.

## What users see

- **Preferences** has a section **Set by your organisation**: what the policy
  decides, what is not applied and why, where the file is and when it was last
  read.
- A setting that the policy decides is locked, with a note beside it: Legacy
  crypto in the settings of hosts and folders and in a quick connection, and the
  update check.
- A device that needs outdated algorithms is refused, and the session says that
  your organisation does not allow them.

Nothing of the user's own is changed. A workspace's files stay as they are,
because colleagues may share them who have no policy, and so do the user's
preferences. Both count again when the policy goes. `enodix-cli inventory` goes
on printing what the workspace says, and adds the outdated algorithms that the
policy forbids (`forbidden_algorithms`).

## When something is wrong with the file

A mistake costs only what it touches. It never closes something the policy does
not mention.

| What is wrong                                                                      | What happens                                                                                                                                                                                         |
| ---------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| A setting this version does not know                                               | It is listed as not applied, with no notice: it may be meant for a later version. Check for typing errors with `enodix-cli policy check`.                                                              |
| A word a setting cannot have                                                       | The setting counts as `forbidden`. The others apply as written.                                                                                                                                      |
| A tab, a missing quote, or another mistake that makes the file invalid YAML         | Each line that begins with a known setting is read by itself, and what can be read applies.                                                                                                          |
| Others can change the file                                                         | Its rules apply.                                                                                                                                                                                     |
| It is not text in UTF-8, it is larger than 256 KiB, or users may not read it        | An enodix that is running keeps the rules it read before. One that starts applies none.                                                                                                              |
| It cannot be read just now, and a user might be the cause                          | An enodix that is running keeps the rules it read before. One that starts forbids both outdated algorithms and the update check until it can read the file. It tries again every five seconds.         |

Every row but the first shows a notice that stays until the file is put right:
in a corner of the window, and on standard error of every `enodix-cli` command.
The notice says what is wrong and where, for the user to pass on.

Save the file as UTF-8. The `>` of Windows PowerShell 5.1 writes UTF-16, and so
does Notepad when told to; enodix does not apply such a file, and says so.
