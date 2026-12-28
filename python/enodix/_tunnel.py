"""Loopback tunnels to the hosts behind jump hosts, opened by the headless
binary (``enodix-cli tunnel``) and kept open while this process runs.

The binary connects each jump chain as the app would (the jump hosts'
stored logins, the host keys the app trusts) and listens on ``127.0.0.1``,
one port per host, and one more per extra device port the script named
(NETCONF on 830, an API on 443, ...). A library connects there instead of
to the host (:func:`endpoint` says where), and checks the device's own host
key against a known-hosts file written here from the keys the app trusts
(``127.0.0.1 <key>`` and ``[127.0.0.1]:<port> <key>`` for every loopback
port of the host, one file per host, as scrapli's paramiko transport
ignores the port). For hosts with legacy crypto on the binary can log in
itself (``legacy_login``, #667), as the libraries lack the outdated
algorithms: such a tunnel takes a login made for it
(:meth:`Tunnels.login`) and shows a host key of its own, which is what the
file then names. The tunnels end when :meth:`Tunnels.close` is called,
when this process exits, or when it is killed: the binary serves until its
standard input, held here, ends.
"""

from __future__ import annotations

import atexit
import json
import logging
import shutil
import subprocess
import tempfile
import threading
from pathlib import Path
from typing import Any, Dict, Iterable, List, Mapping, NamedTuple, Optional, Sequence, Tuple

from ._cli import (
    CLI_NAME,
    END_OF_OPTIONS,
    FORMAT,
    EnodixError,
    approval_line,
    compare_version,
    failure,
    find_cli,
    in_a_job,
    keep_approval,
    leading_options,
)

LOG = logging.getLogger("enodix")

#: Every tunnel process this one started and has not closed.
_OPEN: List["Tunnels"] = []
_OPEN_LOCK = threading.Lock()


class Unreachable(EnodixError):
    """:func:`endpoint` has no address for that port of that host; the
    message says why."""


class Endpoint(NamedTuple):
    """Where to connect for a port of a host."""

    address: str
    port: int


def ports_of(ports: Optional[Iterable[int]]) -> Tuple[int, ...]:
    """The device ports, checked: each an ``int`` from 1 to 65535."""
    if ports is None:
        return ()
    if isinstance(ports, (str, bytes, int)):
        raise ValueError(f"ports must be a list of port numbers, not {ports!r}")
    checked = []
    for port in ports:
        if isinstance(port, bool) or not isinstance(port, int) or not 1 <= port <= 65535:
            raise ValueError(f"{port!r} is not a port: give whole numbers from 1 to 65535")
        checked.append(port)
    return tuple(checked)


class Tunnels:
    """A running ``enodix-cli tunnel``: ``hosts`` maps each host behind
    jump hosts (host id) to ``{"address", "port", "host_keys",
    "known_hosts"}`` when it is tunnelled, with ``"extra_ports"`` (device
    port -> loopback port) when ports were named, or to ``{"error"}``
    saying why not; ``ports`` are the device ports named. With
    ``legacy_login`` it also holds the hosts with legacy crypto on that the
    binary logs in to, those reached directly included: ``"legacy_login"``
    is then true and :meth:`login` gives the login to use there;
    ``legacy_login_errors`` says why it does not for the others. Use as a
    context manager, or call :meth:`close`; it is closed at exit anyway."""

    def __init__(self, args: Sequence[str], ports: Sequence[int] = (), legacy_login: bool = False) -> None:
        self.ports: Tuple[int, ...] = tuple(ports)
        named = [part for port in self.ports for part in ("--port", str(port))]
        if legacy_login:
            named.append("--legacy-login")
        args = list(args)
        # Options go before the end of the options, if the values need one.
        end = args.index(END_OF_OPTIONS) if END_OF_OPTIONS in args else len(args)
        cli = find_cli()
        compare_version(cli)
        job = in_a_job()
        command = [str(cli), *leading_options(job), "tunnel", *args[:end], *named, *args[end:]]
        try:
            self._process = subprocess.Popen(
                command,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
        except OSError as error:
            raise EnodixError(f"cannot start {cli}: {error}") from error
        if not job:
            # The approval of the user's earlier yes, on the first line;
            # stdin then stays open for as long as the tunnels are used.
            assert self._process.stdin is not None
            try:
                self._process.stdin.write(approval_line())
                self._process.stdin.flush()
            except OSError:
                pass
        self.hosts: Dict[str, Dict[str, Any]] = {}
        self.legacy_login_errors: Dict[str, str] = {}
        #: Apart from ``hosts``, which scripts print.
        self._logins: Dict[str, Dict[str, str]] = {}
        self._folder: Optional[Path] = None
        assert self._process.stdout is not None and self._process.stderr is not None
        # Read from the start, so that the binary never waits on a full
        # stderr pipe; kept until the first line is in, logged after.
        self._early: Optional[List[str]] = []
        self._early_lock = threading.Lock()
        reader = threading.Thread(target=self._report, name="enodix tunnel stderr", daemon=True)
        reader.start()
        line = self._process.stdout.readline()
        if not line:
            status = self._process.wait()
            reader.join(10)
            reason = "\n".join(self._early or []).strip()
            raise failure(reason, status)
        with self._early_lock:
            early, self._early = self._early or [], None
        for text in early:
            LOG.warning("tunnel: %s", text.removeprefix(f"{CLI_NAME}: tunnel: "))
        with _OPEN_LOCK:
            _OPEN.append(self)
        try:
            answer = json.loads(line.decode("utf-8"))
            if not isinstance(answer, dict) or answer.get("format") != FORMAT:
                raise EnodixError(
                    f"{cli} speaks another format than {FORMAT}: install the package that "
                    "ships with that version of the app"
                )
            keep_approval(answer)
            self._take(answer["tunnels"])
        except Exception:
            self.close()
            raise

    def _take(self, tunnels: List[Dict[str, Any]]) -> None:
        for entry in tunnels:
            host = entry["host"]
            if entry.get("legacy_login_error"):
                self.legacy_login_errors[host] = entry["legacy_login_error"]
            if entry.get("status") == "direct":
                # Reached directly, and left to the script.
                continue
            if entry.get("status") != "listening":
                self.hosts[host] = {"error": entry.get("reason") or "it is not tunnelled"}
                continue
            if self._folder is None:
                self._folder = Path(tempfile.mkdtemp(prefix="enodix-tunnels-"))
            address, port = entry["address"], entry["port"]
            extra = {int(device): loopback for device, loopback in (entry.get("extra_ports") or {}).items()}
            known_hosts = self._folder / f"known_hosts_{len(self.hosts)}"
            login = entry.get("login")
            own_keys = list(entry["host_keys"])
            # The device's, on its other ports.
            device_keys = list(entry.get("device_host_keys") or []) if login else own_keys
            _write_known_hosts(
                known_hosts,
                [(address, own_keys), (f"[{address}]:{port}", own_keys)]
                + [(f"[{address}]:{loopback}", device_keys) for loopback in extra.values()],
            )
            self.hosts[host] = {
                "address": address,
                "port": port,
                "host_keys": list(entry["host_keys"]),
                "known_hosts": str(known_hosts),
            }
            if extra:
                self.hosts[host]["extra_ports"] = extra
            if login:
                self.hosts[host]["legacy_login"] = True
                self._logins[host] = {"username": login["username"], "password": login["password"]}
                if extra:
                    # The bare address is the tunnel's own key above, and a
                    # library that ignores the port needs the device's here.
                    others = known_hosts.with_name(f"{known_hosts.name}_extra")
                    ports = [(f"[{address}]:{loopback}", device_keys) for loopback in extra.values()]
                    _write_known_hosts(others, [(address, device_keys), *ports])
                    self.hosts[host]["extra_known_hosts"] = str(others)

    def login(self, host: str) -> Optional[Dict[str, str]]:
        """The ``username`` and ``password`` that the tunnel of ``host`` (a
        host id) takes instead of the device's, where the binary logs in to
        the device (``legacy_login``): made for this run, and worth nothing
        elsewhere or later. ``None`` for any other host."""
        login = self._logins.get(host)
        return dict(login) if login else None

    def endpoint(self, host: Mapping[str, Any], port: int) -> Endpoint:
        """Where to connect for the device port ``port`` of ``host`` (a host
        of :func:`enodix.inventory`): see :func:`endpoint`."""
        return endpoint(host, port, self)

    def _report(self) -> None:
        """Passes on what the binary reports while it serves."""
        stderr = self._process.stderr
        assert stderr is not None
        prefix = f"{CLI_NAME}: tunnel: "
        with stderr:
            for raw in iter(stderr.readline, b""):
                text = raw.decode("utf-8", errors="replace").strip()
                if not text:
                    continue
                with self._early_lock:
                    if self._early is not None:
                        self._early.append(text)
                        continue
                LOG.warning("tunnel: %s", text.removeprefix(prefix))

    def close(self) -> None:
        """Ends the tunnels (and every connection through them) and removes
        the known-hosts files."""
        with _OPEN_LOCK:
            if self in _OPEN:
                _OPEN.remove(self)
        process = self._process
        if process.poll() is None:
            try:
                if process.stdin is not None:
                    process.stdin.close()
                process.wait(10)
            except (OSError, subprocess.TimeoutExpired):
                process.kill()
                process.wait()
        if process.stdout is not None:
            process.stdout.close()
        self._logins.clear()
        if self._folder is not None:
            shutil.rmtree(self._folder, ignore_errors=True)
            self._folder = None

    def __enter__(self) -> "Tunnels":
        return self

    def __exit__(self, *_: object) -> None:
        self.close()


@atexit.register
def _close_all() -> None:
    with _OPEN_LOCK:
        running = list(_OPEN)
    for tunnels in running:
        tunnels.close()


#: Why a telnet host with a jump host is not tunnelled (the binary's words).
TELNET_REASON = "it is reached over telnet through a jump host, and only SSH is tunnelled"


def no_chain_reason(host: Mapping[str, Any]) -> str:
    """:data:`TELNET_REASON`, naming raw TCP for a raw host (#133), and the
    proxy for one reached through a proxy alone (#127)."""
    settings = host.get("settings") or {}
    reason = TELNET_REASON
    if host.get("proxy") and not settings.get("jump_host"):
        reason = reason.replace("a jump host", "a proxy")
    return reason.replace("telnet", "raw TCP") if settings.get("protocol") == "raw" else reason


def way_error(host: Mapping[str, Any]) -> Optional[str]:
    """Why nothing may connect to the exported host: its jump host or its
    proxy is set in the workspace but cannot be read (#620), so its own
    address would go around it. ``None`` for any other host, and from an
    ``enodix-cli`` that does not say."""
    return host.get("way_error") or None


def cut_off(host: Mapping[str, Any]) -> bool:
    """Whether the exported host's own address is never used, not even when
    no tunnel carries it: it is reached through a proxy (#127), or
    :func:`way_error` says why."""
    return bool(host.get("proxy") or way_error(host))


def behind(host: Mapping[str, Any]) -> bool:
    """Whether the exported host is reached through jump hosts (a broken
    chain included, and one that cannot be read, whatever the protocol), or
    is an SSH host reached through a proxy (#127): the tunnels carry it, and
    it is never connected to directly."""
    settings = host.get("settings") or {}
    proxied = settings.get("protocol") == "ssh" and bool(host.get("proxy"))
    return bool(host["jump_hosts"] or host["jump_chain_error"] or way_error(host) or proxied)


def _behind_any(host: Mapping[str, Any]) -> bool:
    """:func:`behind`, or a telnet or raw host with a jump host or a proxy
    (the export gives those no chain: only SSH is tunnelled)."""
    settings = host.get("settings") or {}
    return behind(host) or (
        settings.get("protocol") in ("telnet", "raw") and bool(settings.get("jump_host") or host.get("proxy"))
    )


def answer(
    host: Mapping[str, Any],
    port: int,
    tunnel: Optional[Mapping[str, Any]],
    missing: str,
) -> Endpoint:
    """:func:`endpoint`, given the host's entry in :attr:`Tunnels.hosts`
    (``None`` when it has none) and why a host behind jump hosts without
    an entry is not tunnelled."""
    name = host["id"]
    settings = host.get("settings") or {}
    if way_error(host):
        raise Unreachable(f"{name} is not connected to: {way_error(host)}")
    if tunnel is None and not _behind_any(host):
        if settings.get("protocol") == "serial":
            raise Unreachable(f"{name} is a serial host: it has no network address")
        return Endpoint(host["address"], port)
    if tunnel is None:
        why = missing if behind(host) else no_chain_reason(host)
        raise Unreachable(f"{name} is behind jump hosts or a proxy and not tunnelled: {why}")
    if "error" in tunnel:
        raise Unreachable(f"{name} is behind jump hosts or a proxy and not tunnelled: {tunnel['error']}")
    if port == settings.get("port"):
        return Endpoint(tunnel["address"], tunnel["port"])
    loopback = (tunnel.get("extra_ports") or {}).get(port)
    if loopback is None and not _behind_any(host):
        # Tunnelled for its login alone (#667).
        return Endpoint(host["address"], port)
    if loopback is None:
        raise Unreachable(
            f"{name} is behind jump hosts or a proxy and port {port} was not named when the tunnels "
            "were opened (ports=...)"
        )
    return Endpoint(tunnel["address"], loopback)


def endpoint(host: Mapping[str, Any], port: int, tunnels: Optional[Tunnels] = None) -> Endpoint:
    """Where to connect for the device port ``port`` of ``host`` (a host of
    :func:`enodix.inventory`), as ``(address, port)``: for a host behind
    jump hosts, the loopback listener of its tunnel for that port (opened
    with ``tunnels``, with the port named, or the host's own SSH port); for
    any other host, its own address and ``port``. Raises
    :class:`Unreachable`, saying why, for a host behind jump hosts that is
    not tunnelled and for a port that was not named."""
    (port,) = ports_of([port])
    if tunnels is None:
        return answer(host, port, None, "no tunnels were opened (enodix.tunnels(...))")
    return answer(
        host,
        port,
        tunnels.hosts.get(host["id"]),
        "it is not among the hosts the tunnels were opened for",
    )


#: The folder of the known-hosts files written for hosts reached directly
#: (:func:`direct_host_keys`), made at the first and removed at exit.
_DIRECT: Dict[str, Any] = {"folder": None, "count": 0}
_DIRECT_LOCK = threading.Lock()


@atexit.register
def _remove_direct() -> None:
    with _DIRECT_LOCK:
        folder, _DIRECT["folder"] = _DIRECT["folder"], None
    if folder is not None:
        shutil.rmtree(folder, ignore_errors=True)


def direct_host_keys(host: Mapping[str, Any]) -> Optional[Dict[str, Any]]:
    """For an exported host reached directly (not :func:`behind` jump
    hosts): the same entry as a tunnelled host's (``address``, ``port``,
    ``host_keys`` and a ``known_hosts`` file naming only the keys the app
    trusts for it, with an SSH config beside it), so that
    :func:`host_key_options` makes each library check its key as the app
    does. ``None`` when the app trusts no key for it (never connected to in
    the app, or serial): a library left to itself would accept whatever
    key answered. The files are in a folder only this user can read
    (``mkdtemp``), removed when Python exits."""
    keys = list(host.get("host_keys") or [])
    port = (host.get("settings") or {}).get("port")
    if not keys or not port:
        return None
    address = host["address"]
    with _DIRECT_LOCK:
        if _DIRECT["folder"] is None:
            _DIRECT["folder"] = Path(tempfile.mkdtemp(prefix="enodix-host-keys-"))
        folder: Path = _DIRECT["folder"]
        _DIRECT["count"] += 1
        known_hosts = folder / f"known_hosts_{_DIRECT['count']}"
    # The address as written and in lower case (the app matches without
    # regard to case, the libraries look it up as written), each as a bare
    # name (scrapli looks up the bare address whatever the port) and, off
    # port 22, as ``[name]:port`` (paramiko). One file per host, so a bare
    # name says nothing about another port of another host.
    lines = []
    for name in dict.fromkeys([address, address.lower()]):
        for key in keys:
            lines.append(f"{name} {key}\n")
            if port != 22:
                lines.append(f"[{name}]:{port} {key}\n")
    known_hosts.write_text("".join(lines), encoding="utf-8")
    _write_ssh_config(known_hosts)
    return {"address": address, "port": port, "host_keys": keys, "known_hosts": str(known_hosts)}


def _write_known_hosts(path: Path, names: Iterable[Tuple[str, Iterable[str]]]) -> None:
    """``path``, naming the keys of each name, with its SSH config."""
    lines = [f"{name} {key}\n" for name, keys in names for key in keys]
    path.write_text("".join(lines), encoding="utf-8")
    _write_ssh_config(path)


def _write_ssh_config(known_hosts: Path) -> None:
    """For ncclient, which reads a known-hosts file of its choosing only
    through an SSH config (else the user's ~/.ssh/known_hosts)."""
    ssh_config_for(str(known_hosts)).write_text(
        f'Host *\n  UserKnownHostsFile "{known_hosts}"\n', encoding="utf-8"
    )


def legacy_login(login: Mapping[str, Any], one_time: Mapping[str, str]) -> Dict[str, Any]:
    """``login`` (:func:`enodix.credentials`) with what the tunnel takes
    (:meth:`Tunnels.login`) in place of what the device does: the enable
    secret is typed in the session, so it stays the device's."""
    return {
        **login,
        "username": one_time["username"],
        "auth": {"kind": "password", "password": one_time["password"]},
    }


#: How long Netmiko waits for the login at such a tunnel, in seconds: it is
#: answered once the device has answered, and Paramiko's own 30 s are few for
#: an old one that asks a server.
LEGACY_AUTH_TIMEOUT = 120


def ssh_config_for(known_hosts: str) -> Path:
    """The SSH config written beside a tunnel's known-hosts file: it names
    only that file (for ncclient)."""
    path = Path(known_hosts)
    return path.with_name(f"{path.name}_ssh_config")


def host_key_options(tunnel: Mapping[str, Any]) -> Dict[str, Dict[str, Any]]:
    """For a tunnelled host (an entry of :attr:`Tunnels.hosts`, or the
    Nornir host data's ``enodix.tunnel``): the options that make each
    library check the device's host key against the keys the app trusts,
    on the SSH port and on every extra port. By library: ``netmiko``,
    ``scrapli``, ``napalm``'s ``optional_args`` (which its Netmiko-based
    drivers pass on), ``ncclient`` (for ``manager.connect``:
    ``hostkey_verify`` and an ``ssh_config`` that names only the
    known-hosts file) and ``scrapli_netconf`` (as scrapli; where the binary
    logs in to the device, for the extra ports only)."""
    known_hosts = tunnel["known_hosts"]
    netmiko = {
        "ssh_strict": True,
        "system_host_keys": False,
        "alt_host_keys": True,
        "alt_key_file": known_hosts,
    }
    scrapli = {"auth_strict_key": True, "ssh_known_hosts_file": known_hosts}
    return {
        "netmiko": dict(netmiko),
        "scrapli": dict(scrapli),
        "napalm": dict(netmiko),
        "ncclient": {"hostkey_verify": True, "ssh_config": str(ssh_config_for(known_hosts))},
        "scrapli_netconf": {
            **scrapli,
            "ssh_known_hosts_file": tunnel.get("extra_known_hosts") or known_hosts,
        },
    }


def went_elsewhere(exported: Mapping[str, Any], login: Mapping[str, Any]) -> bool:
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
