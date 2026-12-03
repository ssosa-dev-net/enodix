# The headless binary: enodix-cli

`enodix-cli.exe` is a command-line companion to the app, for scripts and
automation. It has no window and does not need the app running. It prints
your inventory as JSON, hands out stored logins and opens tunnels through
jump hosts. It is installed beside `enodix.exe` (and is in the portable
zip); on Linux the packages put `enodix-cli` on the `PATH`.

## Export the inventory

`enodix-cli inventory` prints a workspace's inventory as JSON, each host
with the settings that apply to it (inheritance resolved), its jump hosts,
folders, tags and custom fields. Credential profiles appear by name only,
and custom fields named like a secret (password, key, community, token) are
left out:

```powershell
enodix-cli inventory C:\Work\inventory
enodix-cli inventory C:\Work\inventory --folder Europe/Madrid
enodix-cli inventory C:\Work\inventory --filter "Arista in Madrid"
enodix-cli inventory C:\Work\inventory --host core-r1.yaml --host Lab/sw1.yaml
```

Problems with workspace files are printed as warnings and do not stop the
export. It exits with 1 (and says why) for a missing workspace or an
unknown folder, filter or host, and with 2 for a command line it does not
understand. `enodix-cli --help` lists the options. A value that starts
with `-` goes after `--`, which ends the options
(`enodix-cli secret -- C:\Work\inventory -ro`), or after `=` for an option
(`--folder=-old`, `--host=-spare.yaml`).

## Get a login or a secret

It also hands out logins and opens tunnels, for scripts:

```powershell
enodix-cli credentials C:\Work\inventory Europe/Madrid/core-r1.yaml
enodix-cli secret C:\Work\inventory netbox-token
enodix-cli tunnel C:\Work\inventory --folder Europe/Madrid
enodix-cli tunnel C:\Work\inventory --folder Europe/Madrid --port 830 --port 443
```

`credentials` prints the login of the credential profile a host uses, and
`secret` a named secret of the workspace, as JSON. They come from the
running app when it is open and its vault unlocked; otherwise from the
keychain (Windows Credential Manager, on Linux the Secret Service of the
session: none in an SSH session or WSL, and it says so), or from the vault
after asking its master password on the terminal. A password is never taken from the command line or the
environment, and nothing is written to disk.

## Open tunnels to hosts behind jump hosts

`tunnel` opens a port on `127.0.0.1` for each host behind jump hosts,
through the jump chain the app would use, and serves it until its
standard input ends. It asks no host-key or login question: a jump host or
device whose key the app has not trusted is refused, with the reason in its
output.

Each `--port` adds a port on `127.0.0.1` per host for that device port
(NETCONF on 830, an API on 443, any TCP port), through the same jump
chain; its output lists them as `extra_ports`. Nothing checks that the
device listens there: a connection to a closed port is closed, with the
reason on standard error. The app does not check a device's TLS
certificate through a tunnel; the script decides how to.

## Keep the inventory in step with NetBox or Nautobot

`enodix-cli netbox` reads the devices of a NetBox (or, with `--nautobot`, a
Nautobot) and writes them as host files of a workspace. It goes one way,
from the system into the workspace, and it never deletes anything. It is not
part of the app's window: run it by hand or from a scheduler.

First keep the API token as a named secret of the workspace (**Credentials**,
Secrets), say `netbox-token`. The token is never an argument, a variable or a
file, and never printed. Then look before you write:

```powershell
enodix-cli netbox preview C:\Work\inventory --url https://netbox.example.com --token-secret netbox-token --site madrid --role core-router
enodix-cli netbox apply   C:\Work\inventory --url https://netbox.example.com --token-secret netbox-token --site madrid --role core-router
```

`preview` writes nothing and prints, as JSON, what `apply` would do: each
device as `create`, `exists` (a host of that name is there), `skip` (no
name or no primary IP address) or `fail` (with the reason), the folders it
would create, and the hosts that are `noLongerInNetbox`. Each device also
has `synced`: `true` when its host carries the device's id, so
`apply --update` would rewrite it; `false` for an `exists` host that only has
the same name (never touched) and for every device that is not `exists`.
A summary and every problem go to standard error. Names and texts from the
system are shown with control characters and invisible or text-reordering
characters as `\u{..}`; a device whose name holds one is skipped, and a tag
or custom field that holds one is left out and listed.

What a device becomes:

| NetBox / Nautobot | Host file |
| ----------------- | --------- |
| site (Nautobot: location) | the folder, and `site` |
| name | the host's name |
| primary IP (else primary IPv4, else IPv6), without its prefix length | `address` |
| manufacturer, device type's model, serial | `vendor`, `model`, `serial_number` |
| platform (its slug; Nautobot: its network driver) | `platform` (see below) |
| role (its slug; Nautobot: its name) | `role` |
| rack, position, description | `rack`, `rack_unit`, `description` |
| tags (their slugs) | `tags` |
| custom fields with a value | `custom` (a field whose name says it holds a secret is left out and listed) |
| the device's id | `custom`: `netbox_id` (`nautobot_id`) |

`apply` creates the hosts that are new. With `--update` it also gives the
hosts that carry a device's id (`netbox_id`) that device's current values
(what the device has; anything else in the host file is kept), even if the
host was renamed or moved to another folder. A host with the same name that
someone wrote is never replaced, and a host edited on disk since the
workspace was read is refused, as in any import. A device whose name is that
of another device's host (device 1 was renamed in NetBox and a new device took
its old name) is a `fail` that names the device the host belongs to, with or
without `--update`: rename one of them. Hosts whose device was
removed, or no longer matches the filters, stay as they are: they are listed
as `no_longer_in_netbox` for you to delete yourself.

A platform whose slug names a built-in platform with `-` or `_` told apart no
more (`cisco-ios`, `arista-eos`, `juniper-junos`, `cisco-nxos`) becomes that
platform (`ios`, `eos`, `junos`, `nxos`), so the config backup and the
other jobs find it, unless a platform of your workspace's own
(`_platforms.yaml`) answers to the slug: then it is kept for that one. Any
other slug is kept as it is.

Hosts are found again by `netbox_id` only inside the `--folder` you sync
into: a host moved out of it is created again. Two NetBox (or Nautobot)
instances synced into one folder share one id namespace, so give each its own
`--folder`. `--status` takes what the system's API takes: the name for
Nautobot (`Active`), the lowercase value for NetBox (`active`).

The filters `--site`, `--role`, `--tag` and `--status` (each can be repeated:
any of them matches) narrow the devices, with the slugs NetBox shows; for
Nautobot `--site` is its location. `--folder <path>` is the workspace folder
the site folders go into. Because a narrower filter lists fewer devices,
hosts of the sites you left out show up as `no_longer_in_netbox`: read that
list as "not in this result".

The address must be `https` (plain `http` only for this computer): the token
goes to it. The certificate is always checked; if your NetBox uses your own
certificate authority, give its PEM file with `--ca-file`. There is no way to
turn the check off. Redirects are not followed, and for `http` on this
computer no proxy of the environment is used. An answer larger than 256 MiB
in all is an error: narrow it with a filter.

**Known limits.** Both sides follow the documented APIs (Nautobot 2.x:
`location`, `role`, `tags`, nested objects) and were tested with made-up
answers, not a real NetBox or Nautobot. A device that is not in the result of
one run is never told apart from one that was deleted.

## Remove every saved login

`enodix-cli clear-keychain --yes` removes every saved login (credential
profiles and named secrets, of every workspace) enodix keeps in Windows
Credential Manager (on Linux, in the Secret Service of the session it runs
in), under its name, under the name it had up to 0.8.1 and
under the one only test builds had, and says how many. Without `--yes` it only says how many
it would remove, and removes nothing. The vault is not touched. The
uninstaller runs it when you tick the data box (see [Uninstall](install.md#uninstall)).

## Using it from Python

The Python package in `python/` uses `enodix-cli` for you: see
[Python and Nornir](../../python/README.md).
