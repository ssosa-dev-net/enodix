"""The workspace as a Nornir inventory.

::

    from nornir import InitNornir

    nr = InitNornir(inventory={
        "plugin": "EnodixInventory",
        "options": {"workspace": r"C:\\Work\\inventory", "folder": "Europe/Madrid"},
    })

In a script job of the app, ``InitNornir(inventory={"plugin":
"EnodixInventory"})`` is enough: the workspace is the job's and the
inventory holds only the job's hosts.

Options: ``workspace`` (the folder; in a script job, the job's by default);
at most one of ``folder``
(that folder and below), ``filter`` (a saved filter's name) and ``hosts``
(host ids); ``credentials`` (default ``True``: hand over each host's login
from its credential profile; ``False`` reads no store); ``tunnels``
(default: as ``credentials``; open loopback tunnels to the hosts behind
jump hosts, logging in to the jump hosts with their stored profiles);
``legacy_login`` (default: on when ``credentials`` and ``tunnels`` are; have
enodix log in to the hosts with legacy crypto on, see below);
``tunnel_ports`` (other device ports the tunnels carry, such as
``[830, 443]``; default none); ``allow_unchecked_host_keys`` (default
``False``; see below).

Who gets a login. An SSH login (username, password, key, enable secret) is
put in the **connection options** of the connection plugins that check the
host's key against the keys the app trusts, and nowhere else: not on the
host (``host.username`` and ``host.password`` are ``None``), where every
plugin would read it. The plugins that check, and make the library refuse an
unknown or changed key:

- ``netmiko`` (``nornir_netmiko``): ``ssh_strict``, ``alt_host_keys``;
- ``scrapli`` (``nornir_scrapli``, ``scrapli`` up to 2026.2.20):
  ``auth_strict_key``, ``ssh_known_hosts_file``;
- ``napalm`` (``nornir_napalm``) on the drivers that go through Netmiko,
  ``ios`` and ``nxos_ssh``, with the Netmiko options in ``optional_args``.

The others cannot be made to check the app's keys, so they are given
**no login** unless you name them: ``nornir_paramiko`` (it always accepts
an unknown key), NAPALM's ``junos`` (PyEZ turns checking off),
``iosxr_netconf``, ``eos`` and ``nxos`` (HTTPS, whose certificate is not
checked), and ``nornir_netconf`` (it checks only your own ``~/.ssh/known_hosts``).
An SSH host with no host key the app trusts (never connected to in the app;
trusted only through a certificate authority, which cannot be given to a
library; behind jump hosts and not tunnelled; or an ``enodix-cli`` older than
0.7.0, which reports no keys) gets no login at all
(``enodix.login_withheld`` says why, and a warning names the host): connect to
it once in the app and trust and remember its key. Telnet and serial hosts
have no host key and keep their login on the host.

A host whose login a library would send another way than the app does gets
none either, and a warning says so: a telnet host behind a jump host (its own
address goes around it), one reached by telnet over TLS (the libraries speak
it in clear), a raw TCP host, and an SSH host whose ``platform`` makes Netmiko
connect without SSH (``cisco_ios_telnet``).

A host loaded without a login (``credentials=False``, or no credential
profile) still gets the options that check its key, with no username or
password in them: Nornir takes the script's own from the host, its groups or
the defaults. Nornir takes a host's extras in place of those of the groups and
the defaults, so add a script's own to the host's.

To give a login to a plugin that does not check, or to a host with no
trusted key, on purpose, name it in ``allow_unchecked_host_keys``: ``True``
or a list of host ids (those hosts, for ``netmiko``, ``scrapli`` and ``napalm``
on a Netmiko driver, with the library's own check, which accepts any key
for Netmiko), or a mapping of host id (or ``"*"``) to connection plugin
names, such as ``{"Madrid/lab-r1.yaml": ["paramiko"]}``. Such a plugin is given
the username and password (a key or agent login: the username only; the plugin
finds its key itself). Every host and plugin that gets a login this way is
named in a warning that says whoever answers at its address, a man in the
middle included, receives the password; ``enodix.unchecked_plugins`` lists
them. A host id that is not in the inventory is reported too.

The mapping:

- Each host is a Nornir host named by its host id (``Madrid/core-r1.yaml``,
  unique in the workspace), with ``hostname`` = its management address,
  ``port`` and ``platform`` as resolved (the platform as written, so write
  the name your library expects, such as ``arista_eos``).
- Each folder is a group named by its path (``Madrid/Lab``), whose parent
  group is the folder above; a host is in its own folder's group (hosts at
  the root are in none). Group data: ``description`` and the folder's own
  ``tags``. The app's Nornir import, keeping groups as folders, reads a
  group named ``<parent>/<name>`` below its parent ``<parent>`` back as the
  folder ``<name>``.
- Host data: the custom fields, the built-in fields that are set
  (``vendor``, ``model``, ``serial_number``, ``site``, ``building``,
  ``room``, ``rack``, ``rack_unit``, ``role``, ``description``; a custom
  field of the same name is only in ``enodix.custom``), ``tags`` (every
  tag that applies, inherited ones included), and ``enodix``: ``id``,
  ``name``, ``folder``, ``folders``, ``settings`` (every resolved setting),
  ``login`` (``password``, ``private_key``, ``agent`` or ``None``),
  ``jump_hosts`` (ids, in connect order), ``jump_chain_error``,
  ``behind_jump_host``, ``tunnel`` (``address``, ``port`` and
  ``known_hosts`` of its tunnel, or ``None``), ``tunnel_error`` (why a host
  behind jump hosts is not tunnelled, or ``None``), ``ports`` (for each of
  ``tunnel_ports``, where to connect: ``address`` and ``port``, or the
  ``error`` :func:`enodix.endpoint` gives), ``withheld``
  (secret-named custom fields left out) and ``custom``.
- Logins (in the connection options of the plugins above, see "Who gets a
  login"): a password profile sets ``username`` and ``password``; a key
  profile ``username`` and the key file and its passphrase; an agent profile
  ``username`` and, if it names an agent key (#262), that key: Netmiko and
  NAPALM get it as ``pkey`` (with "only this key", alone: ``allow_agent`` and
  ``use_keys`` false; else first, then the agent's other keys), scrapli with
  "only this key" its public half as ``auth_private_key`` with
  ``IdentitiesOnly=yes``; "only this key" with a key the agent does not hold
  gives no login (``enodix.login_withheld`` says why). An
  enable secret goes to those options too (``secret``,
  ``auth_secondary``). ``enodix.login_plugins`` lists the plugins given a
  login, ``enodix.unchecked_plugins`` those given one unchecked.

Hosts reached through jump hosts are marked (``enodix.behind_jump_host``)
and reached through loopback tunnels (:func:`enodix.tunnels`, opened by
``load`` and kept until the process ends): their ``hostname`` is
``127.0.0.1`` and their ``port`` the tunnel's, and the ``netmiko``,
``scrapli`` and ``napalm`` connection options make the library check the
device's host key against the keys the app trusts (the plugins above). A host that cannot be
tunnelled keeps its own address and gets ``enodix.tunnel_error``, and a
warning names it: a telnet host with a jump host too (only SSH is
tunnelled), even when no tunnel is opened. A host reached through a proxy
(the export's ``proxy``, #127) is tunnelled the same way, with or without
jump hosts; one that is not (a telnet or raw host, a failed tunnel, or
tunnels off) is never connected to directly: its ``hostname`` and
``port`` are ``None`` and it gets no login, so its tasks fail, and
``enodix.tunnel_error`` says why. So does a host whose jump host or proxy is
set in the workspace but cannot be read (the export's ``way_error``).

Hosts with legacy crypto on (the export's ``legacy_login``) may need outdated
algorithms that the libraries no longer have. enodix logs in to those itself,
with the host's stored login and the host keys the app trusts, and carries the
session (``enodix.legacy_login`` true, #667): the connection options of the
plugins that check the host's key then hold the address, port and host key of
a listener on this computer, with a username and password made for this run;
the enable secret stays the device's. ``Host.hostname`` and ``Host.port`` stay
the device's own where it is reached directly, for whatever else a script does
with it; behind jump hosts they are the tunnel's, as above, and every plugin
named in ``allow_unchecked_host_keys`` gets the tunnel's login there. Where
enodix cannot log in, the host is left as it would be without, and
``enodix.legacy_login_error`` and a warning say why.
"""

from __future__ import annotations

import logging
from typing import Any, Dict, Iterable, List, Mapping, Optional, Sequence, Tuple, Union

from nornir.core.inventory import (
    ConnectionOptions,
    Defaults,
    Group,
    Groups,
    Host,
    Hosts,
    Inventory,
    ParentGroups,
)

from . import CliFailed, Folder, EnodixError, LoginsRefused, Tunnels, host_credentials, inventory, tunnels
from ._algorithms import disabled_algorithms
from ._agent_key import AgentKeyRefused, AgentKeys, login_options as _agent_login_options
from ._tunnel import (
    LEGACY_AUTH_TIMEOUT,
    legacy_login as _legacy_login,
    no_chain_reason,
    Unreachable,
    _behind_any,
    answer,
    behind as _behind,
    cut_off as _cut_off,
    direct_host_keys,
    host_key_options,
    ports_of,
    way_error as _way_error,
)

__all__ = ["EnodixInventory", "build_inventory"]

LOG = logging.getLogger("enodix")

#: Built-in host fields copied into the host data when set.
BUILT_IN_FIELDS = (
    "vendor",
    "model",
    "serial_number",
    "site",
    "building",
    "room",
    "rack",
    "rack_unit",
    "role",
    "description",
)
#: The libraries whose connection options get the tunnel's host-key
#: checks (they connect to the host's hostname and port).
SSH_PORT_LIBRARIES = ("netmiko", "scrapli", "napalm")
#: The connection plugins the package fills in a login for.
LOGIN_LIBRARIES = SSH_PORT_LIBRARIES
#: NAPALM drivers that go through Netmiko, to which ``optional_args``
#: reach (``netmiko_helpers.netmiko_args``): the only ones this plugin sets
#: the check of the key against the app's up for. Every other driver (``junos`` through PyEZ, which
#: accepts any key; ``iosxr_netconf``; ``eos`` and ``nxos`` over HTTPS...)
#: gets no login unless named.
NAPALM_CHECKED_DRIVERS = ("ios", "nxos_ssh")
#: Those that hand Paramiko's options on: they go through Netmiko, whether
#: or not they check the host key.
NAPALM_NETMIKO_DRIVERS = (*NAPALM_CHECKED_DRIVERS, "iosxr")
#: NAPALM drivers that do not check it (a host on one of these platforms gets
#: no NAPALM login by default, and a warning says so).
NAPALM_UNCHECKED_DRIVERS = ("junos", "iosxr", "iosxr_netconf", "eos", "nxos")
#: What ``True`` and a list of host ids stand for in ``allow_unchecked_host_keys``:
#: the plugins that can check a key (see ``_host``). Other plugins, and NAPALM on
#: another driver, are named in a mapping.
DEFAULT_PLUGINS = frozenset({"@checkable"})
#: Host data keys of the package's own, which no field replaces.
RESERVED = ("tags", "enodix")


class EnodixInventory:
    """Nornir inventory plugin: the workspace's hosts and folders, with the
    logins of their credential profiles and tunnels to the hosts behind
    jump hosts (see the module documentation)."""

    def __init__(
        self,
        workspace: Optional[Folder] = None,
        folder: Optional[str] = None,
        filter: Optional[str] = None,
        hosts: Optional[Union[str, Iterable[str]]] = None,
        credentials: bool = True,
        tunnels: Optional[bool] = None,
        tunnel_ports: Optional[Iterable[int]] = None,
        allow_unchecked_host_keys: Union[bool, Iterable[str], Mapping[str, Iterable[str]]] = False,
        legacy_login: Optional[bool] = None,
    ) -> None:
        self.workspace = workspace
        self.folder = folder
        self.filter = filter
        # Read twice (the inventory, the tunnels), so a generator is kept.
        self.hosts = hosts if hosts is None or isinstance(hosts, str) else list(hosts)
        self.credentials = credentials
        self.tunnels = credentials if tunnels is None else tunnels
        #: Whether enodix logs in to the hosts with legacy crypto on (#667).
        self.legacy_login = (
            self.credentials and self.tunnels if legacy_login is None else legacy_login
        )
        #: Other device ports the tunnels carry (checked here, before
        #: anything is read).
        self.tunnel_ports = ports_of(tunnel_ports)
        #: Which connection plugins of which hosts get their login
        #: unchecked (checked here, before anything is read).
        self.allow_unchecked_host_keys = _allowed(allow_unchecked_host_keys)
        #: The tunnels :meth:`load` opened, if any.
        self.opened: Optional[Tunnels] = None

    def load(self) -> Inventory:
        exported = inventory(
            self.workspace,
            folder=self.folder,
            filter=self.filter,
            hosts=self.hosts,
        )
        logins = _logins(exported) if self.credentials else {}
        tunnelled, failure = self._tunnel(exported)
        one_time: Dict[str, Dict[str, str]] = {}
        not_logged_in: Dict[str, str] = {}
        for host in self._legacy(exported):
            login = self.opened.login(host) if self.opened else None
            if login:
                one_time[host] = login
            elif self.opened and host in self.opened.legacy_login_errors:
                not_logged_in[host] = self.opened.legacy_login_errors[host]
            elif failure:
                not_logged_in[host] = failure
        return build_inventory(
            exported,
            logins,
            tunnelled,
            failure,
            self.tunnel_ports,
            self.allow_unchecked_host_keys,
            one_time,
            not_logged_in,
        )

    def _legacy(self, exported: Mapping[str, Any]) -> List[str]:
        """The hosts enodix is to log in to (#667); none from an
        ``enodix-cli`` that cannot."""
        if not (self.legacy_login and self.credentials and self.tunnels):
            return []
        return [host["id"] for host in exported["hosts"] if host.get("legacy_login")]

    def _tunnel(
        self, exported: Mapping[str, Any]
    ) -> Tuple[Mapping[str, Mapping[str, Any]], Optional[str]]:
        """The tunnels to the hosts behind jump hosts, or why there are none."""
        legacy = bool(self._legacy(exported))
        if not legacy and not any(_behind(host) for host in exported["hosts"]):
            return {}, None
        if not self.tunnels:
            return {}, "no tunnel was opened: the inventory was loaded with tunnels off"
        try:
            self.opened = tunnels(
                exported["workspace"]["root"],
                folder=self.folder,
                filter=self.filter,
                hosts=self.hosts,
                ports=self.tunnel_ports,
                **({"legacy_login": True} if legacy else {}),
            )
        except EnodixError as error:
            return {}, f"the tunnels could not be opened: {error}"
        return self.opened.hosts, None


def _allowed(value: Any) -> Dict[str, frozenset]:
    """``allow_unchecked_host_keys`` as given, as ``{host id or "*": the
    connection plugins that get the login unchecked}``. ``True``: every
    host, the plugins that can check a key (Netmiko, scrapli, and NAPALM on
    a driver of :data:`NAPALM_CHECKED_DRIVERS`); a list of host ids: those
    hosts, the same plugins; a mapping of host id (or
    ``"*"``) to a list of connection plugin names (``paramiko``,
    ``netconf``, ...). Anything else (a bare string, a number, a string for
    plugin names) is refused: a typo must not turn the check off."""
    if value is None or value is False:
        return {}
    if value is True:
        return {"*": DEFAULT_PLUGINS}
    if isinstance(value, Mapping):
        allowed: Dict[str, frozenset] = {}
        for host, plugins in value.items():
            if (
                not isinstance(host, str)
                or isinstance(plugins, (str, bytes, int))
                or not all(isinstance(plugin, str) for plugin in plugins)
            ):
                raise ValueError(
                    "allow_unchecked_host_keys maps a host id to a list of connection plugin "
                    f"names, not {host!r}: {plugins!r}"
                )
            allowed[host] = frozenset(plugins)
        return allowed
    if isinstance(value, (str, bytes, int)):
        raise ValueError(
            "allow_unchecked_host_keys is False, True, a list of host ids or a mapping of host "
            f"ids to plugin names, not {value!r}"
        )
    ids = list(value)
    if not all(isinstance(item, str) for item in ids):
        raise ValueError("allow_unchecked_host_keys holds host ids (strings)")
    return {item: DEFAULT_PLUGINS for item in ids}


def _logins(exported: Mapping[str, Any]) -> Dict[str, Dict[str, Any]]:
    """Each host's login (by host id), each from a check of that host
    (#395): never one host's answer for another of the same profile. A
    refused host stops the load, naming every refused host and why. One
    that nothing may connect to (:func:`_way_error`) is not asked for: it
    gets no login, and does not keep the others from loading."""
    root = exported["workspace"]["root"]
    ids = [
        host["id"]
        for host in exported["hosts"]
        if host["settings"]["credential_profile"] and not _way_error(host)
    ]
    if not ids:
        return {}
    try:
        answers = host_credentials(root, ids)
    except CliFailed as error:
        raise CliFailed(
            f"cannot get the logins of the inventory's hosts: {error}. Set the profile up, "
            "limit the inventory to other hosts, or load it with credentials=False",
            error.status,
            error.reason,
        ) from error
    refused = {host: answer["refused"] for host, answer in answers.items() if answer["login"] is None}
    exports = {host["id"]: host for host in exported["hosts"]}
    for host, answer in answers.items():
        if answer["login"] is not None and host in exports and _went_elsewhere(exports[host], answer["login"]):
            refused[host] = "its workspace files were changed while the inventory was loaded: load it again"
    missing = [host for host in ids if host not in answers]
    for host in missing:
        refused[host] = "enodix-cli gave no answer for it"
    if refused:
        raise LoginsRefused(
            f"the login of {len(refused)} host(s) was refused, so nothing was loaded: "
            + "; ".join(f"{host}: {reason}" for host, reason in refused.items())
            + ". Confirm a waiting login in the app or with enodix-cli logins accept, set the "
            "profile up, limit the inventory to other hosts, or load it with credentials=False",
            refused,
        )
    return {host: answers[host]["login"] for host in ids}


def _went_elsewhere(exported: Mapping[str, Any], login: Mapping[str, Any]) -> bool:
    """Whether ``login`` was checked for another place than ``exported`` has
    the host at: the two are read one after the other. An ``enodix-cli`` that
    does not say where it checked it is taken at its word."""
    place = login.get("place")
    if not place:
        return False
    settings = exported["settings"]
    here = {
        "address": exported["address"],
        "proxy": exported.get("proxy"),
        **{key: settings.get(key) for key in ("protocol", "port", "telnet_tls", "jump_host")},
    }
    return any(place.get(key) != value for key, value in here.items())


def _other_way(exported: Mapping[str, Any], tunnelled: bool) -> Optional[str]:
    """Why a library would send the host's login another way than the app
    does, though it is not cut off (:func:`_cut_off`); ``None`` when it would
    not. Such a host gets no login unless a plugin is named for it."""
    settings = exported["settings"]
    protocol = settings.get("protocol")
    if protocol == "ssh":
        platform = (settings.get("platform") or "").lower()
        if "_telnet" in platform or "_serial" in platform:
            return (
                f"its platform {settings['platform']} makes Netmiko connect without SSH, though its "
                "protocol is ssh: name the SSH platform, or set the protocol the device is reached over"
            )
        return None
    if _behind_any(exported) and not tunnelled:
        return f"{no_chain_reason(exported)}: its login would go to its own address, around it"
    if protocol == "raw":
        return "it is reached over raw TCP, over which the app sends no login either"
    if settings.get("telnet_tls"):
        return "it is reached by telnet over TLS, and the libraries would send its login in clear"
    return None


def build_inventory(
    exported: Mapping[str, Any],
    logins: Optional[Mapping[str, Mapping[str, Any]]] = None,
    tunnelled: Optional[Mapping[str, Mapping[str, Any]]] = None,
    tunnel_failure: Optional[str] = None,
    tunnel_ports: Sequence[int] = (),
    allow_unchecked_host_keys: Any = False,
    legacy_logins: Optional[Mapping[str, Mapping[str, str]]] = None,
    legacy_login_errors: Optional[Mapping[str, str]] = None,
) -> Inventory:
    """The Nornir inventory of an export (:func:`enodix.inventory`) with
    the given logins (:func:`enodix.credentials`, by host id) and tunnels
    (:attr:`enodix.Tunnels.hosts`); ``tunnel_failure`` says why a host
    behind jump hosts that has no tunnel entry is not tunnelled;
    ``tunnel_ports`` are the extra device ports the tunnels were opened
    with, answered for every host in ``enodix.ports``. An SSH host whose key
    is not checked (``enodix.host_key_checked`` False), or a plugin that does
    not check the key, is given no login unless ``allow_unchecked_host_keys``
    names it (see the module documentation). ``legacy_logins`` are the logins
    of the tunnels that log in to their host (:meth:`enodix.Tunnels.login`),
    ``legacy_login_errors`` why others do not."""
    allow = _allowed(allow_unchecked_host_keys)
    logins = logins or {}
    tunnelled = tunnelled or {}
    legacy_logins = legacy_logins or {}
    legacy_login_errors = legacy_login_errors or {}
    defaults = Defaults()
    groups = Groups()
    for folder in exported["folders"]:
        data: Dict[str, Any] = {"tags": list(folder["tags"])}
        if folder.get("description") is not None:
            data["description"] = folder["description"]
        groups[folder["path"]] = Group(name=folder["path"], data=data, defaults=defaults)
    for path, group in groups.items():
        parent = path.rpartition("/")[0]
        if parent in groups:
            group.groups = ParentGroups([groups[parent]])

    hosts = Hosts()
    # The agent's keys, listed once if a profile names one (#262).
    agent_keys = AgentKeys()
    # What the computer's policy forbids (#496).
    disabled = disabled_algorithms(exported)
    if disabled:
        # For the hosts given no options of their own below. On the defaults,
        # not the host: Nornir takes a host's extras instead of a group's or
        # the defaults', so there they would undo a script's own (its
        # ssh_strict, say). Not for napalm: nornir_napalm writes each host's
        # port into the optional_args it is given, which would be shared. A
        # fortinet host here offers every modern key exchange (see
        # _for_netmiko): only its own options could hold its list.
        for plugin in ("netmiko", "paramiko"):
            defaults.connection_options[plugin] = ConnectionOptions(
                extras={"disabled_algorithms": dict(disabled)}
            )
    refused: List[str] = []
    unchecked: List[str] = []
    agent_refused: List[str] = []
    allowed: List[str] = []
    napalm_withheld: List[str] = []
    other_way: List[str] = []
    for named in sorted(set(allow) - {"*"} - {host["id"] for host in exported["hosts"]}):
        LOG.warning(
            "allow_unchecked_host_keys names %s, which is not a host of this inventory "
            "(a mistyped id?): it opens nothing",
            named,
        )
    for exported_host in exported["hosts"]:
        tunnel = dict(tunnelled.get(exported_host["id"]) or {})
        # Why a host behind jump hosts with no tunnel entry has none.
        missing = (
            _way_error(exported_host)
            or (no_chain_reason(exported_host) if _telnet_behind(exported_host) else tunnel_failure)
            or "it is not tunnelled"
        )
        if _behind_any(exported_host) and not tunnel:
            tunnel = {"error": missing}
        entry = tunnelled.get(exported_host["id"])
        # One tunnelled for its login alone (#667) is named as it is itself.
        entry = entry if _behind_any(exported_host) else None
        ports = _ports(exported_host, tunnel_ports, entry, missing)
        host = _host(
            exported_host,
            logins.get(exported_host["id"]),
            tunnel,
            ports,
            groups,
            defaults,
            allow.get("*", frozenset()) | allow.get(exported_host["id"], frozenset()),
            agent_keys,
            disabled,
            legacy_logins.get(exported_host["id"]),
        )
        host.data["enodix"]["legacy_login_error"] = legacy_login_errors.get(exported_host["id"])
        hosts[host.name] = host
        error = host.data["enodix"]["tunnel_error"]
        if error:
            refused.append(f"{host.name} ({error})")
        # A proxied host with no tunnel has no address: its reason is the
        # tunnel's, not a host key.
        cut_off = _cut_off(exported_host) and host.data["enodix"]["tunnel"] is None
        data = host.data["enodix"]
        if data["login_withheld"] and not cut_off:
            # Withheld for its agent key (#262) once its host key is checked
            # (or it has none to check), else for its host key.
            ssh = exported_host["settings"].get("protocol") == "ssh"
            if _other_way(exported_host, data["tunnel"] is not None):
                other_way.append(f"{host.name} ({data['login_withheld']})")
            elif data["login"] == "agent" and (data["host_key_checked"] or not ssh):
                agent_refused.append(f"{host.name} ({data['login_withheld']})")
            else:
                unchecked.append(host.name)
        if (
            data["login_plugins"]
            and "napalm" not in data["login_plugins"]
            and exported_host["settings"].get("platform") in NAPALM_UNCHECKED_DRIVERS
        ):
            napalm_withheld.append(f"{host.name} ({exported_host['settings']['platform']})")
        if host.data["enodix"]["unchecked_plugins"]:
            allowed.append(f"{host.name} ({', '.join(host.data['enodix']['unchecked_plugins'])})")
    for problem in exported.get("problems", []):
        LOG.warning("workspace problem: %s: %s", problem["file"], problem["message"])
    if unchecked:
        LOG.warning(
            "%d host(s) have no host key the app trusts, so they were given NO login (no "
            "username, password, key or enable secret; enodix.login_withheld): connect to each "
            "once in the app and trust and remember its key, or name it in "
            "allow_unchecked_host_keys to send the login unchecked: %s",
            len(unchecked),
            ", ".join(unchecked),
        )
    if other_way:
        LOG.warning(
            "%d host(s) were given NO login, as a library would send it another way than the app "
            "does: %s",
            len(other_way),
            "; ".join(other_way),
        )
    if agent_refused:
        LOG.warning(
            "%d host(s) log in with an SSH agent key that is the only one their profile "
            "allows, and it cannot be used, so they were given NO login: %s",
            len(agent_refused),
            "; ".join(agent_refused),
        )
    if allowed:
        LOG.warning(
            "allow_unchecked_host_keys: %d host(s) give their login to a connection plugin "
            "that does not check the host key against the app's (no key is trusted for the "
            "host, or the plugin cannot check it), so whoever answers at their address (a "
            "man in the middle included) receives the password: %s",
            len(allowed),
            ", ".join(allowed),
        )
    if napalm_withheld:
        LOG.warning(
            "%d host(s) are on a NAPALM driver that does not check the host key against the "
            "app's, so NAPALM was given NO login for them and a NAPALM task fails to "
            "authenticate: name the plugin for the host to accept that, as in "
            "allow_unchecked_host_keys={'<host id>': ['napalm']}: %s",
            len(napalm_withheld),
            ", ".join(napalm_withheld),
        )
    if legacy_login_errors:
        LOG.warning(
            "%d host(s) with legacy crypto on are not logged in to by enodix, so a library that "
            "lacks their algorithms cannot connect (enodix.legacy_login_error): %s",
            len(legacy_login_errors),
            "; ".join(f"{host} ({error})" for host, error in legacy_login_errors.items()),
        )
    if refused:
        LOG.warning(
            "%d host(s) behind jump hosts or a proxy could not be tunnelled (enodix.tunnel_error); "
            "those behind jump hosts keep their own address, those behind a proxy, or whose jump "
            "host or proxy cannot be read, get none and no login, so their tasks fail: %s",
            len(refused),
            "; ".join(refused),
        )
    return Inventory(hosts=hosts, groups=groups, defaults=defaults)


def _telnet_behind(host: Mapping[str, Any]) -> bool:
    """A telnet host with a jump host: the export gives it no chain, and only
    SSH is tunnelled, so a script cannot reach it."""
    return _behind_any(host) and not _behind(host)


def _ports(
    exported: Mapping[str, Any],
    ports: Sequence[int],
    tunnel: Optional[Mapping[str, Any]],
    missing: str,
) -> Dict[int, Dict[str, Any]]:
    """For each port, where to connect (``address``, ``port``) or why not
    (``error``): the answers of :func:`enodix.endpoint`; ``missing`` says
    why a host behind jump hosts with no tunnel entry is not tunnelled."""
    answers: Dict[int, Dict[str, Any]] = {}
    for port in ports:
        try:
            address, loopback = answer(exported, port, tunnel, missing)
        except Unreachable as error:
            answers[port] = {"error": str(error)}
        else:
            answers[port] = {"address": address, "port": loopback}
    return answers


def _host(
    exported: Mapping[str, Any],
    login: Optional[Mapping[str, Any]],
    tunnel: Mapping[str, Any],
    ports: Dict[int, Dict[str, Any]],
    groups: Groups,
    defaults: Defaults,
    allowed: frozenset = frozenset(),
    agent_keys: Optional[AgentKeys] = None,
    disabled: Optional[Mapping[str, List[str]]] = None,
    one_time: Optional[Mapping[str, str]] = None,
) -> Host:
    settings = exported["settings"]
    custom = dict(exported["custom"])
    jump_hosts = [jump["id"] for jump in exported["jump_hosts"]]
    data: Dict[str, Any] = {key: value for key, value in custom.items() if key not in RESERVED}
    for field in BUILT_IN_FIELDS:
        if exported.get(field) is not None:
            data[field] = exported[field]
    data["tags"] = list(exported["tags"])
    # enodix logs in to it (#667): the plugins that check go to the tunnel
    # with its login. One reached directly keeps its own address for the rest.
    door = tunnel if one_time and login and "port" in tunnel else None
    beside = door is not None and not _behind_any(exported)
    if beside:
        tunnel = {}
    listening = "port" in tunnel
    # Reached through a proxy and not tunnelled (#127): never connected to
    # directly, which would skip the proxy and look its name up here. It
    # gets no address, no port and no login; its tasks fail. The same for one
    # whose jump host or proxy cannot be read (#620).
    cut_off = _cut_off(exported) and not listening
    data["enodix"] = {
        "id": exported["id"],
        "name": exported["name"],
        "folder": exported["folder"],
        "folders": list(exported["folders"]),
        "settings": settings,
        "login": login["auth"]["kind"] if login else None,
        "jump_hosts": jump_hosts,
        "jump_chain_error": exported["jump_chain_error"],
        "behind_jump_host": _behind_any(exported),
        "tunnel": (
            {key: tunnel[key] for key in ("address", "port", "known_hosts")} if listening else None
        ),
        "tunnel_error": tunnel.get("error"),
        "ports": ports,
        "legacy_login": door is not None,
        "withheld": list(exported["withheld"]),
        "custom": custom,
    }
    # Whose keys the libraries check: a tunnelled host's from its tunnel, a
    # host reached directly over SSH from the keys the app trusts for it.
    ssh = settings.get("protocol") == "ssh"
    checked: Optional[Mapping[str, Any]] = None
    if door is not None:
        checked = door
    elif listening:
        checked = tunnel
    elif not _behind_any(exported) and ssh:
        checked = direct_host_keys(exported)
    other_way = _other_way(exported, listening)
    if other_way:
        # Nor does a plugin named by ``True`` or a list get it: it is said
        # for hosts whose key is not checked, not for one gone around.
        checked = None
        allowed = allowed - {"@checkable"}
    data["enodix"]["host_key_checked"] = checked is not None
    # "Only this key" with a key the agent does not hold: no login (#262).
    agent_refusal: Optional[str] = None
    own_login = login
    if door is not None and login is not None and one_time is not None:
        login = _legacy_login(login, one_time)
    try:
        username, password, extras = _login(login, agent_keys, ssh)
    except AgentKeyRefused as error:
        agent_refusal = str(error)
        username, password, extras = None, None, {}
    options: Dict[str, ConnectionOptions] = {}
    granted: List[str] = []
    unchecked: List[str] = []
    # "Only this key": the plugins that cannot be held to it get no login.
    only_key = ssh and login is not None and _only_this_key(login)
    if beside and own_login is not None:
        # For those that go to the device themselves.
        only_key = _only_this_key(own_login)
    only_key_withheld: List[str] = []
    host_username: Optional[str] = None
    host_password: Optional[str] = None
    key_options = host_key_options(dict(checked)) if checked is not None else {}
    napalm_checks = settings.get("platform") in NAPALM_CHECKED_DRIVERS
    if login is None:
        # The script brings its own login: the key is checked all the same.
        for plugin in LOGIN_LIBRARIES if checked is not None and ssh else ():
            if plugin != "napalm" or napalm_checks:
                options[plugin] = _plugin_options(plugin, None, None, key_options[plugin])
    elif cut_off or agent_refusal is not None:
        pass
    elif not ssh and other_way is None:
        # Telnet and serial have no host key to check: the login stays on
        # the host, as it always was.
        host_username, host_password = username, password
        options = _connection_options(extras)
    else:
        # An SSH login goes into the connection options of the plugins that
        # check the host key against the app's (or that the user named), and
        # nowhere else: not on the host, where every plugin would read it.
        if "@checkable" in allowed:
            allowed = (allowed - {"@checkable"}) | {"netmiko", "scrapli"}
            if napalm_checks:
                allowed |= {"napalm"}
        for plugin in [*LOGIN_LIBRARIES, *sorted(allowed - set(LOGIN_LIBRARIES))]:
            checks = (
                checked is not None
                and plugin in LOGIN_LIBRARIES
                and (plugin != "napalm" or napalm_checks)
            )
            if not checks and plugin not in allowed:
                continue
            if only_key and not _honours_one_key(plugin, settings.get("platform")):
                # It would offer the agent's other keys (#262): no login.
                only_key_withheld.append(plugin)
                continue
            if beside and not checks:
                # It goes to the device itself, with the device's login.
                try:
                    theirs = _login(own_login, agent_keys, ssh)
                except AgentKeyRefused as error:
                    LOG.warning("%s: %s is given no login: %s", exported["id"], plugin, error)
                    continue
                options[plugin] = _plugin_options(plugin, theirs[0], theirs[1], theirs[2].get(plugin, {}))
                unchecked.append(plugin)
                granted.append(plugin)
                continue
            values = dict(extras.get(plugin, {}))
            if checks:
                values.update(key_options[plugin])
            else:
                unchecked.append(plugin)
            if door is not None and plugin in ("netmiko", "napalm"):
                values["auth_timeout"] = LEGACY_AUTH_TIMEOUT
            options[plugin] = _plugin_options(plugin, username, password, values)
            if beside and door is not None:
                options[plugin].hostname, options[plugin].port = door["address"], door["port"]
            granted.append(plugin)
    if disabled and ssh:
        _leave_out(options, settings.get("platform"), disabled)
    if only_key_withheld:
        LOG.warning(
            "%s logs in with only one SSH agent key, which %s cannot be held to: %s given no login",
            exported["id"],
            ", ".join(only_key_withheld),
            "it is" if len(only_key_withheld) == 1 else "they are",
        )
        if not granted and agent_refusal is None:
            agent_refusal = (
                f"its profile allows only one SSH agent key, which {', '.join(only_key_withheld)} "
                "cannot be held to"
            )
    data["enodix"]["login_plugins"] = granted
    data["enodix"]["unchecked_plugins"] = unchecked
    data["enodix"]["login_withheld"] = (
        _way_error(exported)
        or f"it is reached through a proxy and not tunnelled: {tunnel.get('error') or 'no tunnel'}"
        if login is not None and cut_off
        else other_way
        if login is not None and other_way and not granted
        else _withheld_reason("host_keys" in exported)
        if login is not None and ssh and checked is None and not granted
        else agent_refusal
        if agent_refusal is not None
        else _withheld_reason("host_keys" in exported)
        if login is not None and ssh and not granted
        else None
    )
    folder = exported["folder"]
    return Host(
        name=exported["id"],
        hostname=tunnel["address"] if listening else None if cut_off else exported["address"],
        username=host_username,
        password=host_password,
        port=tunnel["port"] if listening else None if cut_off else settings["port"],
        platform=settings["platform"],
        groups=ParentGroups([groups[folder]] if folder in groups else []),
        data=data,
        connection_options=options,
        defaults=defaults,
    )


def _withheld_reason(reports_keys: bool) -> str:
    """Why an SSH host with a login got none."""
    if not reports_keys:
        return (
            "this enodix-cli does not report host keys (it is older than 0.7.0): install the "
            "version that matches the package, then connect to the host once in the app"
        )
    return (
        "the app trusts no host key for it (a key trusted only through a certificate "
        "authority does not count): connect to it once in the app and trust and remember its "
        "key, or name it in allow_unchecked_host_keys"
    )


def _plugin_options(
    plugin: str, username: Optional[str], password: Optional[str], extras: Mapping[str, Any]
) -> ConnectionOptions:
    """The connection options of one plugin with the login in them
    (``napalm``'s extras go into its ``optional_args``)."""
    return ConnectionOptions(
        username=username,
        password=password,
        extras={"optional_args": dict(extras)} if plugin == "napalm" else dict(extras),
    )


def _leave_out(
    options: Dict[str, ConnectionOptions],
    platform: Optional[str],
    disabled: Mapping[str, List[str]],
) -> None:
    """Has the plugins in ``options`` offer none of the ``disabled``
    algorithms (#496)."""
    if "netmiko" in options:
        options["netmiko"].extras["disabled_algorithms"] = _for_netmiko(platform, disabled)
    if "paramiko" in options:
        options["paramiko"].extras["disabled_algorithms"] = dict(disabled)
    if "napalm" in options and platform in NAPALM_NETMIKO_DRIVERS:
        options["napalm"].extras["optional_args"]["disabled_algorithms"] = dict(disabled)


def _for_netmiko(platform: Optional[str], disabled: Mapping[str, List[str]]) -> Dict[str, List[str]]:
    """``disabled``, with what Netmiko itself leaves out for a FortiGate: it
    does so only when it is given no key exchanges to disable."""
    given = dict(disabled)
    if platform in ("fortinet", "fortinet_ssh"):
        try:
            from netmiko.fortinet.fortinet_ssh import FortinetSSH
            from paramiko import Transport

            others = [name for name in Transport._preferred_kex if name not in FortinetSSH.preferred_kex]
        except (ImportError, AttributeError):  # not installed, or another version
            return given
        given["kex"] = [*given["kex"], *others]
    return given


def _only_this_key(login: Mapping[str, Any]) -> bool:
    """Whether ``login`` is an agent login held to the one key it names."""
    auth = login.get("auth") or {}
    return auth.get("kind") == "agent" and bool((auth.get("key") or "").strip()) and bool(auth.get("only_this_key"))


def _honours_one_key(plugin: str, platform: Optional[str]) -> bool:
    """Whether ``plugin`` can be held to one agent key (#262): Netmiko and
    scrapli, and NAPALM on its Netmiko-based drivers (the others, PyEZ and
    ncclient among them, read no ``pkey`` and use the whole agent and
    ``~/.ssh`` keys themselves)."""
    if plugin == "napalm":
        return platform in NAPALM_CHECKED_DRIVERS
    return plugin in ("netmiko", "scrapli")


def _login(
    login: Optional[Mapping[str, Any]],
    agent_keys: Optional[AgentKeys] = None,
    ssh: bool = True,
) -> "tuple[Optional[str], Optional[str], Dict[str, Dict[str, Any]]]":
    """Username, password and each library's connection extras for a
    login (``napalm``'s go into its ``optional_args``). An agent login that
    names a key gets it (:func:`enodix._agent_key.login_options`, #262);
    raises :class:`enodix._agent_key.AgentKeyRefused` when it allows only
    that key and the agent does not hold it. Not over telnet or serial
    (``ssh`` false), where no key is used."""
    if not login:
        return None, None, {}
    auth = login["auth"]
    netmiko: Dict[str, Any] = {}
    scrapli: Dict[str, Any] = {}
    napalm: Dict[str, Any] = {}
    password = None
    if auth["kind"] == "password":
        password = auth["password"]
    elif auth["kind"] == "private_key":
        netmiko.update(use_keys=True, key_file=auth["key_file"])
        scrapli["auth_private_key"] = auth["key_file"]
        napalm.update(use_keys=True, key_file=auth["key_file"])
        if auth.get("passphrase") is not None:
            netmiko["passphrase"] = auth["passphrase"]
            scrapli["auth_private_key_passphrase"] = auth["passphrase"]
            napalm["passphrase"] = auth["passphrase"]
    elif auth["kind"] == "agent" and ssh:
        # The key the profile names, alone or first (#262).
        agent = _agent_login_options(auth, agent_keys)
        netmiko.update(agent["paramiko"])
        napalm.update(agent["paramiko"])
        scrapli.update(agent["scrapli"])
    if login.get("enable_secret") is not None:
        netmiko["secret"] = login["enable_secret"]
        scrapli["auth_secondary"] = login["enable_secret"]
        napalm["secret"] = login["enable_secret"]
    extras = {"netmiko": netmiko, "scrapli": scrapli, "napalm": napalm}
    return login["username"], password, {name: values for name, values in extras.items() if values}


def _connection_options(extras: Mapping[str, Mapping[str, Any]]) -> Dict[str, ConnectionOptions]:
    """Nornir connection options from each library's extras."""
    options: Dict[str, ConnectionOptions] = {}
    for library, values in extras.items():
        if values:
            options[library] = _plugin_options(library, None, None, values)
    return options
