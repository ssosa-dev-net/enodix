# enodix for Python

Your enodix workspace as a [Nornir](https://nornir.tech) inventory, so that
existing Nornir, Netmiko, scrapli and NAPALM scripts run against it from an
ordinary shell, with the logins of your credential profiles: no password in
a script, a file or an environment variable.

The package is pure Python (3.10 or newer). It reads everything through the
app's headless binary, `enodix-cli`, and needs nothing else; the Nornir
plugin needs Nornir, which you install yourself (with the libraries you
use).

The app's own Python environment (Settings → Python), which installs
the package and the libraries you tick, needs Python 3.12 or newer when it
is made from a Windows ARM64 Python: PyYAML, which Netmiko and NAPALM
need, has Windows ARM64 builds only from 3.12. Elsewhere, and in an
environment of your own, 3.10 is enough for the package itself.

## Installing

The wheel ships with the app, in the `python` folder beside `enodix.exe`
(and in the portable zip), so its version always matches the app's. Install
it from that file:

```powershell
pip install "$env:LOCALAPPDATA\enodix\python\enodix-<version>-py3-none-any.whl"
pip install nornir nornir-netmiko   # or nornir-scrapli, nornir-napalm
```

On Linux the .deb and .rpm packages put the wheel in
`/usr/lib/enodix/python/` and `enodix-cli` in `/usr/bin`:

```sh
pip install /usr/lib/enodix/python/enodix-<version>-py3-none-any.whl
```

The same wheel is on [PyPI](https://pypi.org/project/enodix/), for a
requirements file or a machine where the app's folder is out of reach. Pin
it to the version of the app you have (`enodix-cli --version` prints it):

```sh
pip install "enodix==<version>"
```

A plain `pip install enodix` takes the newest release, which may be newer
than your app (see the warning below).

The package finds `enodix-cli` through the `ENODIX_CLI` variable if set
(the app sets it for scripts it starts), else at the Windows installer's
location (`%LOCALAPPDATA%\enodix\enodix-cli.exe`), else on `PATH` (where
the Linux packages put it). If it is in none of them, it says where it
looked: set `ENODIX_CLI` to the binary's path (for example inside the
portable folder). The AppImage keeps both inside the image: for scripts run
outside the app, install a package instead, or unpack the image
(`--appimage-extract`) and use `squashfs-root/usr/bin/enodix-cli` and the
wheel in `squashfs-root/usr/lib/enodix/python/`.

The package and the binary should be the same version. When they are not
(the app was upgraded and the package in your own environment was not, say),
the package warns once, when it first runs the binary, with a
`enodix.VersionWarning` naming both versions: install the wheel of the
app's version. It goes on all the same; only a change of the binary's JSON
format stops it. Names that start with `-` (a secret called `-ro`, a folder
`-old`) are handed to the binary as names; a binary older than this package
refuses them.

## The Nornir inventory

```python
from nornir import InitNornir
from nornir_netmiko.tasks import netmiko_send_command

nr = InitNornir(
    inventory={
        "plugin": "EnodixInventory",
        "options": {"workspace": r"C:\Work\inventory", "folder": "Europe/Madrid"},
    }
)
print(nr.run(task=netmiko_send_command, command_string="show version"))
```

Options:

| Option         | Meaning                                                                                                                                                                                                  |
| -------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `workspace`    | The workspace folder (required).                                                                                                                                                                         |
| `folder`       | Only the hosts in this folder and the folders below it.                                                                                                                                                  |
| `filter`       | Only the hosts of this saved filter.                                                                                                                                                                     |
| `hosts`        | Only these host ids (a list), such as `Madrid/core-r1.yaml`.                                                                                                                                             |
| `credentials`  | `True` (default): hand over each host's login; `False` reads no store.                                                                                                                                   |
| `tunnels`      | Tunnel to the hosts behind jump hosts (default: as `credentials`).                                                                                                                                       |
| `tunnel_ports` | Other device ports the tunnels carry, such as `[830, 443]` (below).                                                                                                                                      |
| `legacy_login` | Have enodix log in to the hosts with Legacy crypto on, for the libraries that lack their algorithms (default: when `credentials` and `tunnels` are on; [below](#devices-that-need-outdated-algorithms)). |

Give at most one of `folder`, `filter` and `hosts`.

What you get:

- **Hosts** are named by their host id (the host file's path in the
  workspace, unique), with `hostname` = the management address, and `port`
  and `platform` as the app resolves them, inheritance included. The platform
  is passed on as written: use the name your library expects (`arista_eos`,
  `cisco_ios`, ...); the app's platform definitions accept those names too.
- **Groups** are the folders, named by their path (`Europe/Madrid`); a
  folder's parent group is the folder above it, and a host is in its own
  folder's group. Group data: `description` and the folder's own `tags`.
  The app's Nornir import with **Keep groups as folders** reads such
  groups back as the same folders (`Europe/Madrid` below `Europe` is the
  folder `Madrid` in `Europe`).
- **Host data**: the custom fields, the built-in fields that are set
  (`vendor`, `model`, `serial_number`, `site`, `building`, `room`, `rack`,
  `rack_unit`, `role`, `description`), `tags` (every tag that applies,
  inherited ones included), and `enodix` with the rest: `id`, `name`,
  `folder`, `folders`, `settings` (every resolved setting), `login`
  (`password`, `private_key`, `agent` or `None`), `jump_hosts`,
  `jump_chain_error`, `behind_jump_host`, `tunnel`, `tunnel_error`,
  `ports` (see below), `withheld` and `custom` (all the custom fields; a custom field
  with a built-in field's name is only here).
  Custom fields whose names say they hold a secret are never exported (they
  are listed in `withheld`). Filter as usual:
  `nr.filter(F(tags__contains="core"))`, `nr.filter(site="MAD")`.
- **Logins** come from each host's credential profile, checked for each
  host by itself (one run of `enodix-cli credentials --host ...` for many
  hosts; never one host's answer reused for another host of the same
  profile):
  - a password profile sets `username` and `password`;
  - a key profile sets `username` and, in the `netmiko`, `scrapli` and
    `napalm` connection options, the key file and its passphrase
    (`use_keys`/`key_file`/`passphrase`, `auth_private_key`/
    `auth_private_key_passphrase`, `optional_args`);
  - an agent profile sets `username`, and the library uses your SSH agent
    itself (Netmiko and NAPALM get `allow_agent`). If the profile names a
    key, Netmiko and NAPALM get that key as `pkey` (signed by the agent):
    with **Only this key** alone (`allow_agent` and `use_keys` false),
    otherwise first; scrapli, with **Only this key**, gets its public half
    as `auth_private_key` with `IdentitiesOnly=yes`. **Only this key** with
    a key the agent does not hold gives the host no login
    (`enodix.login_withheld` says why), and other plugins (NAPALM drivers
    that do not go through Netmiko among them) get none. A key is picked
    by its fingerprint or comment, never a certificate's comment;
  - an enable secret goes to those options too (`secret`,
    `auth_secondary`).

  A host without a profile has no login. **A host whose login is refused
  stops the load**: a host that waits for your yes (see "Approvals on a
  computer without the app" below: a host file this computer has not seen,
  a changed address or profile), or a profile that is not set up on this
  computer. Nothing is loaded rather than an inventory that quietly lacks a
  host or gives it no login: the error, `enodix.LoginsRefused` (an
  `EnodixError`), names every refused host and why, and its `refused` maps
  each host id to the reason. Confirm the login, set the profile up, limit
  the inventory to other hosts, or load with `credentials: False`.

Credentials come from the running app (unlocked) like from an SSH agent.
While the app runs it decides what it gives: a script it runs as a job
gets only the logins of the job's hosts. Any other program (`enodix-cli`
or a script with the Nornir plugin you start yourself in a terminal) gets
only those of the workspace open in the app, and only once you say yes:
the app asks in its window, naming the program, and hands your script a
key with the yes. The package keeps that key in memory for as long as
your script runs and gives it to each `enodix-cli` it starts on its
standard input (never in the environment, an argument or a file), so your
script is asked once; Nornir's threads wait for that one answer rather
than each asking. The next run of your script asks again, and so does
`enodix-cli` run by hand, each time. The key holds until you take it back
in the app's Logins view, the app closes, or 8 hours pass. Without an answer within a
minute, or with the window hidden or the vault locked, it is refused; a
login of another workspace is always refused while the app runs. With the app closed, from the keychain, or from the vault after asking for
its master password in your terminal. Without a terminal (or with a console
nobody sees, as a scheduled task run while nobody is logged on has) and
without the running app unlocked, a vault is refused at once, saying so:
unattended runs against a vault that is not unlocked in the running app are
deliberately impossible.

### Approvals on a computer without the app

Some logins wait for your yes before they are handed out: a host file this
computer has not seen (a `git pull` that adds hosts), a host whose address,
port, proxy, way of logging in, TLS or profile changed, and the first use
of a proxy login at a proxy. A named secret goes to a proxy only once it
is marked as a proxy login. Until then `enodix-cli` refuses that host's
login (and its tunnel), with the reason, which names the command to run.

The app gives these approvals in its card of the logins that wait and in
its Logins view. On a host that runs only the package (a Linux
automation server with no desktop), give them with `enodix-cli`, as the
same user, in a terminal on that host (an SSH session will do):

```sh
enodix-cli logins list ~/inventory          # what waits, and its digest
enodix-cli logins accept ~/inventory        # shows it again and asks
enodix-cli proxy-login mark ~/inventory corp-proxy
```

For a pipeline with nobody at a terminal, read `logins list` yourself and
give the digest it printed: `enodix-cli logins accept ~/inventory
--expect-digest <digest>` confirms exactly that listing, and is refused if
anything changed since. The package never confirms anything by itself.
The digest ties the yes to a listing, not to a person: a program running as
the same user could list and accept as well, as it could write the app's
data folder, so such code is outside what this protects against.

The first approval written for a workspace (`logins accept`, `proxy-login
mark`) makes the folder it was given from the workspace's approved one on
this computer; listing ties it to nothing. If your pipeline checks the
workspace out at a new path for each build, give approvals and run your
scripts from one path you keep: another checkout of the same workspace is
then refused until it is approved in the app. See
[Confirm waiting logins and mark proxy logins](../docs/guide/cli.md#confirm-waiting-logins-and-mark-proxy-logins).

### Host keys and who gets the login

The headless binary gives each host the keys the app trusts for its address
and port (`host_keys` in `enodix.inventory()`), and the plugin makes the
libraries check an SSH host's key against them, reached directly or through a
tunnel (below): a known-hosts file per host with those keys. A device
answering with another key is refused. `enodix.host_key_checked` says whether
a host's key is checked so.

The login (username, password, key, enable secret) goes into the connection
options of the plugins that check, and nowhere else: `host.username` and
`host.password` are `None`, because every connection plugin reads those.

| Plugin                                           | Checks the app's keys? | Login by default |
| ------------------------------------------------ | ---------------------- | ---------------- |
| `nornir_netmiko`                                 | yes                    | yes              |
| `nornir_scrapli` (scrapli up to 2026.2.20)       | yes                    | yes              |
| `nornir_napalm`, drivers `ios` and `nxos_ssh`    | yes (through Netmiko)  | yes              |
| `nornir_napalm`, `junos` (PyEZ turns it off)     | no                     | no               |
| `nornir_napalm`, `iosxr_netconf`                 | no                     | no               |
| `nornir_napalm`, `eos` and `nxos` (HTTPS)        | no (no TLS check)      | no               |
| `nornir_paramiko` (always accepts a new key)     | no                     | no               |
| `nornir_netconf` (your own `~/.ssh/known_hosts`) | no                     | no               |

A plugin that is not in the table is treated as one that does not check. A
host the app trusts no key for gets **no login at all**: no username,
password, key or enable secret (`enodix.login_withheld` says why, the plugin's
warning names it). That is a host never connected to in the app, a host
trusted only through a certificate authority (the plugin cannot hand that to a
library), a host behind jump hosts that could not be tunnelled, and any host
when `enodix-cli` is older than 0.7.0 (it reports no keys; install the
matching version). Connect to the host once in the app and trust and remember
its key. Telnet and serial hosts have no host key and keep their login.

A host whose login a library would send another way than the app does gets
none either, with the reason in `enodix.login_withheld` and a warning:

- a telnet host behind a jump host: only SSH is tunnelled, and the host's own
  address goes around the jump host;
- a host reached by telnet over TLS (`telnet_tls`): the libraries speak telnet
  in clear only;
- a raw TCP host: the app sends no login there itself;
- an SSH host whose `platform` makes Netmiko connect without SSH, such as
  `cisco_ios_telnet`: name the SSH platform.

`True` or a list in `allow_unchecked_host_keys` does not cover these; a
mapping that names the plugin for the host does.

A host loaded without a login (`credentials=False`, or no credential profile)
still gets the options that check its key, with no username or password in
them, so your script's own login goes to the device the app knows. Nornir
takes a host's extras in place of those of its groups and the defaults: add
your own (an enable `secret`, say) to the host's.

The inventory and the logins are read one after the other. A host whose place
changed in between is refused, as the login was checked for another place:
load the inventory again.

To give the login to a host with no trusted key, or to a plugin that does not
check, on purpose, name it in `allow_unchecked_host_keys`: a list of host ids
(or `True`) for Netmiko, scrapli and NAPALM's Netmiko drivers, or a mapping of
host id (or `"*"`) to plugin names:

```python
InitNornir(inventory={"plugin": "EnodixInventory", "options": {
    "workspace": r"C:\Work\inventory",
    "allow_unchecked_host_keys": {
        "Madrid/lab-r1.yaml": ["netmiko", "paramiko"],
    },
}})
```

Such a plugin is given the username and password (for a key or agent login,
the username only: the plugin finds its key itself). Every host and plugin
that gets a login this way is named in a warning that says whoever answers at
its address, a man in the middle included, receives the password, each time
the inventory is loaded; `enodix.unchecked_plugins` lists them, and
`enodix.login_plugins` every plugin given a login. A host id that is not in
the inventory is reported. `nr.filter(F(enodix__host_key_checked=True))` keeps
only the checked hosts.

### Hosts behind jump hosts

The libraries make their own SSH connections and know nothing of the app's
jump hosts, so for the hosts behind them the plugin starts
`enodix-cli tunnel`: it connects each jump chain as the app does (the
jump hosts' stored credential profiles or your agent, the host keys the
app trusts, legacy crypto, connect timeouts) and listens on a port of
`127.0.0.1` per host, only there. Those hosts get `hostname` `127.0.0.1`
and that `port`, so scripts run unchanged; hosts behind the same jump host
share its connection. The data keeps `enodix.behind_jump_host` and
`enodix.jump_hosts`, and `enodix.tunnel` says where the tunnel listens.
The tunnels close when the script ends, however it ends, killed included
(the binary serves only while the pipe the plugin holds stays open).
`enodix.tunnels(...)` opens them without Nornir.

A host the app reaches through a proxy (its first hop's `proxy` setting,
in the export as `proxy`) is tunnelled the same way, even with no jump
host: each connection to its tunnel goes through the proxy, never
directly. It is marked `enodix.behind_jump_host` too. Unlike a host behind
jump hosts, one behind a proxy that is not tunnelled (a telnet or raw host,
a tunnel that failed, or `tunnels=False`) does not keep its own address:
its `hostname` and `port` are `None` and it gets no login, so its tasks
fail rather than connect around the proxy, and `enodix.tunnel_error` says
why. The same goes for a host whose jump host or proxy is set in the
workspace but cannot be read (the export's `way_error`), whatever its
protocol: `enodix.endpoint` refuses it too.

Nothing is asked and nothing is trusted on your behalf. A host is not
tunnelled, keeps its own address and carries the reason in
`enodix.tunnel_error` (and a warning names it) when:

- its chain is broken, or a jump host on it has no stored credential
  profile, or asks a question at login (a one-time code, say);
- a jump host's key is not the one the app trusts, or the app has never
  trusted one (the reason names its fingerprint);
- the app has not trusted the **device's** host key yet: connect to it once
  in the app (Trust and remember);
- it is reached over telnet: only SSH is tunnelled, so telnet hosts behind
  jump hosts stay out of reach of scripts. They are marked
  `enodix.behind_jump_host` all the same (`jump_hosts` stays empty: the
  app works out a chain only for SSH; `enodix.settings.jump_host` names
  the jump host).

Leave such hosts out with `nr.filter(F(enodix__tunnel_error=None))`.

The device's host key is checked by the library, which now sees
`127.0.0.1` and the tunnel's port: the plugin writes a known-hosts file per
tunnelled host with the keys the app trusts for the device (as
`127.0.0.1 <key>` and `[127.0.0.1]:<port> <key>`) and turns checking on in
the connection options: Netmiko (`ssh_strict`, `alt_key_file`), scrapli
(`auth_strict_key`, `ssh_known_hosts_file`; its paramiko transport ignores
the port, hence a file per host) and NAPALM (`optional_args`, which the
drivers that log in through Netmiko pass on: `ios`, `nxos_ssh`, and `eos`
when its `transport` is `ssh`). A device whose key changed is refused.
NAPALM's other drivers (`junos`, `iosxr`, ...) do not check the key
through the tunnel.

#### Other ports: NETCONF, HTTPS APIs

A tunnel reaches the host's SSH port, and the other device ports you name
with the `tunnel_ports` option (`enodix.tunnels(..., ports=[...])`
without Nornir): any TCP port, such as 830 for NETCONF or 443 for eAPI,
RESTCONF or NX-API. They go through the same jump chain and the same jump
connection as the SSH port, for every tunnelled host of the inventory,
each on a port of `127.0.0.1` of its own. `hostname` and `port` stay the
SSH endpoint; `enodix.ports` in the host data says, for each named port,
where to connect (`{"address": ..., "port": ...}`) or why that host cannot
be reached on it (`{"error": ...}`), for hosts behind jump hosts and hosts
reached directly alike (those get their own address and the port itself),
so the same task runs in a flat lab and behind a bastion:

```python
nr = InitNornir(inventory={"plugin": "EnodixInventory", "options": {
    "workspace": r"C:\Work\inventory", "tunnel_ports": [830, 443]}})

def facts(task):
    where = task.host["enodix"]["ports"][830]   # {"address", "port"} or {"error"}
    ...
```

No connection plugin is set up for the named ports: your task passes the
address and port to its library. NAPALM's `eos` driver, which uses eAPI
unless given `optional_args: {transport: ssh}`, is still pointed at
`hostname` and `port`, the SSH endpoint: run it over SSH, or give it
the 443 answer's address and port yourself. Nothing is probed when the tunnels open:
a port the device does not listen on fails when something connects to it,
that connection only, and the reason is logged as a `enodix` warning
(`port 830: ...`). Naming ports changes nothing about which hosts are
tunnelled: a host refused for its SSH port is refused for all of them.

**Host keys on SSH-based ports.** The app keeps the keys it trusts for a
device's SSH port; a device shows the same key on its NETCONF port, so the
known-hosts file of a tunnelled host lists those keys for every loopback
port of the host. `enodix.host_key_options(tunnel)` (with
`task.host["enodix"]["tunnel"]` or an entry of `Tunnels.hosts`) gives the
options that turn checking on, by library:

- **ncclient** (`manager.connect`): `hostkey_verify=True` and an
  `ssh_config` file written beside the known-hosts file whose only line is
  its `UserKnownHostsFile`: ncclient reads a known-hosts file of its
  choosing only through an SSH config (without one it checks against your
  own `~/.ssh/known_hosts`). A device that shows another key is refused
  with `SSHUnknownHostError`. One limit of ncclient's: it asks the device
  only for the type of the keys it knows, by the key's name, and an RSA
  key's name is `ssh-rsa` (SHA-1), which current devices no longer offer.
  So when the app trusts only an RSA key for a device that offers RSA only
  as `rsa-sha2-256`/`-512`, ncclient fails with "no acceptable host key"
  before any key is checked. Devices that also have an Ed25519 or ECDSA
  key, which the app prefers, are not affected.
- **scrapli-netconf** (`NetconfDriver`): `auth_strict_key=True` and
  `ssh_known_hosts_file`, as for scrapli. Tried with its `paramiko`
  transport; its default `system` transport hands the file to OpenSSH and
  was not tried.

Another key is refused by both. Other NETCONF stacks are not given a key
here: PyEZ (`junos-eznc`, which NAPALM's `junos` driver uses) does not
check the key through the tunnel, as noted above.

**TLS ports (HTTPS: eAPI, RESTCONF, NX-API, gNMI over TLS).** The app does
not check a device's certificate, here or anywhere: it carries the bytes.
Through a tunnel your script connects to `127.0.0.1`, so the certificate's
name cannot match, and device certificates are usually self-signed
anyway. The path is protected (SSH) up to the last jump host; from there
to the device, your script's own certificate check is the only one. Pin
the device's certificate or CA in your script (with `requests`, `verify=`
a CA file, and a name check that accepts `127.0.0.1` for that device), or
turn the check off knowingly (`verify=False`) as the example below does.

While a script runs, any local program can reach the devices' tunnelled
ports (as with `ssh -L`); it still needs their logins, or, where enodix logs in
to the device ([below](#devices-that-need-outdated-algorithms)), the login made
for that run.

If a jump host goes down mid-run, the connections through it break at
once (the library reports a closed socket) and the reason is logged as a
`enodix` warning; the next connection tries the chain again.

Other limits: the libraries keep their own host-key handling for hosts
reached directly (they do not read the app's known hosts); telnet and
serial hosts are exported as they are (see `enodix.settings.protocol`),
with no telnet-specific driver names.

## Devices that need outdated algorithms

Some old devices speak only SSH algorithms that are no longer considered
safe. The app reaches them with **Legacy crypto** on
([Legacy crypto](../docs/guide/legacy-crypto.md)). The libraries do not have
those algorithms: Paramiko 5, which the app installs and Netmiko and NAPALM
connect with, dropped the SHA-1 key exchanges and the `ssh-rsa` host keys, and
no option brings them back (`Incompatible ssh peer (no acceptable kex
algorithm)`).

So for the hosts with Legacy crypto on, enodix logs in to the device itself,
with the host's stored login and the host key the app trusts, by its jump hosts
and proxy. The library connects to enodix instead, on a port of `127.0.0.1`,
with modern SSH and a username and password made for this run.

**With Nornir there is nothing to do.** The connection options of Netmiko,
scrapli and NAPALM's Netmiko drivers (`ios`, `nxos_ssh`) lead there, with that
login and its host key checked. `enodix.legacy_login` in the host data is true
for those hosts. `hostname` and `port` stay the device's own where the app
reaches it directly; behind a jump host or proxy they are the tunnel's, as for
any such host. **A task that connects to such a host by itself**, with another
library and the login of `enodix.credentials`, is refused at the tunnel, which
takes only its own login: turn `legacy_login` off for it. `legacy_login: False` in the plugin's options turns it off. Turn it off if such a
host also speaks modern SSH and the script should connect to it by itself, say.

**Without Nornir**, ask for it, and connect with the login it gives:

```python
with enodix.tunnels(hosts=["Madrid/old-sw1.yaml"], legacy_login=True) as tunnels:
    tunnel = tunnels.hosts["Madrid/old-sw1.yaml"]      # "legacy_login": True
    connection = ConnectHandler(
        device_type="cisco_ios",
        host=tunnel["address"],
        port=tunnel["port"],
        auth_timeout=120,
        **tunnels.login("Madrid/old-sw1.yaml"),        # username, password
        **enodix.host_key_options(tunnel)["netmiko"],
    )
```

The enable secret stays the device's, from `enodix.credentials`: it is typed in
the session. A named port (`ports=[830]`) of such a host behind a jump host goes
to the device itself, with the device's login.

Good to know:

- Where enodix cannot log in (no stored login, no trusted host key), the host is left as it would be without,
  and `enodix.legacy_login_error` and a warning say why. Without Nornir,
  `Tunnels.legacy_login_errors` does. So it is for some of them when there are
  more than the system gives a program sockets for (often about 1000).
- If the device asks a question at login, such as a one-time code, that shows only
  when the script connects: the login is refused, and a warning says why.
- Each connection of the script is one login to the device. If the device refuses
  the login, the library reports a failed authentication, and enodix does not
  try that host again in this run. If it cannot be reached or shows another host
  key, the login works and opening the session fails; the reason is an `enodix`
  warning.
- The library's login waits until the device has answered. Netmiko and NAPALM are
  given 120 seconds for it by the plugin. scrapli keeps its own limit
  (`timeout_socket` and `timeout_transport`, 30 seconds or less).
- Only sessions go through: a terminal, a command, SFTP or another subsystem. Port forwards do
  not.
- Netmiko types the username and password again for a few platforms (`cisco_wlc`).
  They are the ones of this run, so the device refuses them. Use a snippet job
  there.

If it does not fit: a snippet job, a config backup or a file job goes over the
app's own connection, and so does a script that
[drives a session open in the app](#drive-a-session-open-in-the-app).

**Where your organisation forbids outdated algorithms**
([policy](../docs/guide/policy.md)), the Nornir plugin and **Fill in from
devices** have Paramiko, Netmiko and the NAPALM drivers that go through
Netmiko (`ios`, `nxos_ssh`, `iosxr`) leave them out too, with the libraries'
`disabled_algorithms` option. NAPALM gets it only for the hosts whose login the
plugin gives NAPALM. A script that connects without Nornir, gives NAPALM a login
of its own, or sets connection options on Nornir's groups or defaults, adds it
itself;
`None` is the libraries' default:

```python
exported = enodix.inventory(hosts=["Madrid/r1.yaml"])
ConnectHandler(..., disabled_algorithms=enodix.disabled_algorithms(exported))
```

scrapli has no such option, whatever its transport, and NAPALM's other drivers
(`junos`, `iosxr_netconf`) are not given one: they offer what they offer. This
keeps a script to the rule; it cannot hold a script that goes round it.

## Script jobs

The app runs a script of the workspace (any `.py` file in the workspace
folder or below it) as a job: "Run script…" on a folder, a saved filter or a
host. It uses the Python chosen in Settings → Python, runs the script
once in the workspace folder, shows its output (stdout and stderr) as it
comes and keeps it with the other job results; exit status 0 counts as
succeeded, anything else as failed. Cancel ends the process.

The script finds the job in its environment:

| Variable             | Meaning                                                   |
| -------------------- | --------------------------------------------------------- |
| `ENODIX_WORKSPACE`   | The workspace folder: the default `workspace` everywhere. |
| `ENODIX_JOB_TARGETS` | A JSON file naming the job's hosts (`hosts`: host ids).   |
| `ENODIX_CLI`         | The headless binary beside the app.                       |
| `ENODIX_AGENT_TOKEN` | The job's token: the binary asks the app with it.         |

While `ENODIX_JOB_TARGETS` is set, the binary (and so this package) shows
only the job's hosts and hands over only their logins: a folder, filter or
host limit of the script's own narrows that further, a host outside the job
is refused, and so is any other workspace (the workspace's named secrets
stay readable). The app enforces the same for what it gives out: it
answers the job's processes, with or without the token, only with the
job's hosts' logins (and their jump hosts'), and the token is refused in
any other process and once the job has ended. So in a job this is enough:

```python
from nornir import InitNornir

nr = InitNornir(inventory={"plugin": "EnodixInventory"})
```

The script has no console: a vault the running app has not unlocked is
refused rather than asked for. Pre-flight leaves out the hosts behind jump
hosts that cannot be tunnelled (a broken chain, a jump host with no stored
profile, telnet), with the reason.

### Drive a session open in the app

A script job can also type into a session you have open in the app and
read what it shows, once you let it. `enodix.session("r1")` asks you, in
the app, to let this run drive the open sessions of `r1` (a host's name
or id), and waits for your answer:

```python
import enodix

r1 = enodix.session("r1")          # a card in the app: tick r1, allow
r1.send("terminal length 0")
r1.send("show version")
print(r1.expect("/r1[>#] ?$/", timeout=20))   # up to and including the prompt
try:
    r1.expect("never shows", timeout=5)
except enodix.SessionTimedOut:
    print("not there:", r1.read())
```

- `send(text, enter=True)` types the text, each line followed by Enter
  (the last too unless `enter=False`), and returns how many lines went. It
  goes as a paste of it would: the command guard asks about a line such
  as `reload`, on a production host you see the text and confirm it
  before the first line goes (every send, with its Enter or without), and
  your paste settings apply. The guard and that question look at the whole
  line the device runs: `send("rel", enter=False)` then `send("oad")` is
  asked about as `reload`. A line with a control character is refused, and
  so is a session in the multi-send group; at most 32 KiB go in one send.
  A refusal raises `CliFailed`: nothing was sent, unless the session
  stopped taking the lines part way (you took it back, say), when the
  message says how many went.
- `expect(pattern, timeout=None)` waits until `pattern` shows (plain
  text, or a regular expression between slashes) and returns what showed
  up to and including it; after `timeout` seconds (30 by default, an
  hour at most) it raises `SessionTimedOut` (`kind` `"timed_out"`, exit
  status `EXIT_TIMED_OUT`), and what did show stays for the next read.
  `read()` returns what showed since the last `read` or `expect`.
  `dropped` is true when more than 1 MiB came unread and the oldest of it
  was let go. A script that does not read never holds the session back.
- `enodix.sessions("r1", "r2")` asks for several at once (none named: any
  session of the job's workspace); `enodix.granted_sessions()` lists what
  this run holds, with `ended` saying why a grant ended.

Only sessions of the job's workspace are offered, never one another run
holds, and only to a script the app runs as a job (outside one, these raise
`EnodixError` at once). Say no, or leave two of its questions unanswered,
and the run can ask no more. A grant ends when the script ends, when the
session closes or reconnects, when you take it back in the app, when you
type, paste, click or send a break in that session (nothing of that paste
goes), or when a snippet's steps start there: the script's next call says
so.
What a script sends is in the session log and the activity record. The
text goes to the binary on its standard input, never on a command line.

## Fill in from devices

"Fill in from devices…" on a folder (or "Fill in from device…" on a host)
asks each device for its vendor, model, serial number and OS version. The
app runs this package's own script, `python -m enodix.enrich`, as a script
job with the Python chosen in Settings; it needs
[NAPALM](https://napalm.readthedocs.io/) in that Python (`pip install
napalm`, or tick NAPALM in the app's Python setup). Pre-flight keeps the
hosts reached over SSH with a stored credential profile whose platform
definition answers to a NAPALM driver that checks the device's host key:
`ios`, `eos`, `nxos_ssh` (also for a platform named `nxos`) and `iosxr`.
Hosts behind jump hosts are kept too, through the tunnels above, unless a
jump host has no stored profile or the chain is broken. A host on NAPALM's
`junos` or `iosxr_netconf` driver is left out with the reason: those drivers
do not check the key, so they get no login. Each device is asked with its
own login, on the host's SSH port (EOS over SSH, not eAPI), at most 10 at
once. A host whose key the app has not trusted yet is not logged in to:
pre-flight says so, and the host's result says to connect to it once in the
app. The key a device presents is then checked against the app's, directly
or through a tunnel. The script writes what it found to the file `ENODIX_FACTS_FILE`
names; nothing is written to the workspace until you review it in the app
and apply: empty fields are filled, typed values are replaced only on the
hosts you tick. The OS version goes to the custom field `os_version`.

Verified with NAPALM 5.2 against cEOS 4.36 and IOS-XE 17.3 (CSR 1000v). Not
verified against an IOS XR or NX-OS device.

## Without Nornir

```python
import enodix

token = enodix.secret(r"C:\Work\inventory", "netbox-token")  # a named secret
export = enodix.inventory(r"C:\Work\inventory", filter="Edge")  # the binary's JSON
login = enodix.credentials(r"C:\Work\inventory", "Madrid/core-r1.yaml")
# Many hosts, each checked by itself: host id -> {"login", "refused"}
answers = enodix.host_credentials(r"C:\Work\inventory", ["Madrid/core-r1.yaml", "Madrid/core-r2.yaml"])
with enodix.tunnels(r"C:\Work\inventory", folder="Madrid") as opened:
    print(opened.hosts)  # host id -> address, port, known_hosts (or error)
```

`enodix.tunnels(workspace, ..., ports=[830, 443])` also carries those
device ports: each tunnelled host's entry gains `extra_ports`, device port
-> loopback port (without `ports` the entries are as above).

**Where do I connect?** `enodix.endpoint(host, port, tunnels)` (or
`tunnels.endpoint(host, port)`) takes a host of `enodix.inventory(...)`
and a device port and returns `(address, port)`: the tunnel's listener for
a host behind jump hosts, the host's own address and `port` for a host
reached directly (with or without tunnels). For a host behind jump hosts
that is not tunnelled, or a port that was not named, it raises
`enodix.Unreachable` (a `EnodixError`) with the reason. The host's own
SSH port is always answered.

NETCONF on 830 with ncclient, the device's key checked:

```python
import enodix
from ncclient import manager

ws = r"C:\Work\inventory"
hosts = enodix.inventory(ws, folder="Madrid")["hosts"]
with enodix.tunnels(ws, folder="Madrid", ports=[830]) as opened:
    for host in hosts:
        address, port = opened.endpoint(host, 830)
        login = enodix.credentials(ws, host["id"])
        tunnel = opened.hosts.get(host["id"])
        checks = enodix.host_key_options(tunnel)["ncclient"] if tunnel else {}
        with manager.connect(host=address, port=port, username=login["username"],
                             password=login["auth"]["password"], look_for_keys=False,
                             allow_agent=False, device_params={"name": "junos"},
                             **checks) as session:
            print(host["id"], session.get_config(source="running").data_xml[:200])
```

eAPI on 443 over HTTPS with requests (the certificate is not checked: see
"TLS ports" above):

```python
import enodix, requests

ws = r"C:\Work\inventory"
hosts = enodix.inventory(ws, filter="Arista")["hosts"]
with enodix.tunnels(ws, filter="Arista", ports=[443]) as opened:
    for host in hosts:
        address, port = opened.endpoint(host, 443)
        login = enodix.credentials(ws, host["id"])
        answer = requests.post(
            f"https://{address}:{port}/command-api",
            json={"jsonrpc": "2.0", "method": "runCmds", "id": 1,
                  "params": {"version": 1, "cmds": ["show version"]}},
            auth=(login["username"], login["auth"]["password"]), verify=False)
        print(host["id"], answer.json()["result"][0]["version"])
```

Errors are `enodix.EnodixError` (`CliNotFound`, `CliFailed` with the
binary's `status` and `reason`, or `Unreachable`). `CliFailed.kind` names
the status: `"failed"` (1), `"usage"` (2), and for `enodix-cli run` and
`backup` `"skipped"` (3: every host that ran finished, but hosts were left
out; `--allow-skipped` makes it 0), `"not_kept"` (4: the run finished but
could not be kept whole with the app's runs) and `"not_run"` (5: with
`--scheduled`, nothing ran). The statuses are also `enodix.EXIT_OK`,
`EXIT_FAILED`, `EXIT_USAGE`, `EXIT_SKIPPED`, `EXIT_NOT_KEPT` and
`EXIT_NOT_RUN`. A binary of another
version than the package is a `enodix.VersionWarning` (a `UserWarning`),
given once; silence it with `warnings.filterwarnings("ignore",
category=enodix.VersionWarning)`.
