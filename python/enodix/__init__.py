"""The workspace of the app, for Python scripts.

Everything goes through the app's headless binary (``enodix-cli``), found
by :func:`find_cli`: the resolved inventory, a host's login from its
credential profile, and named secrets. Credentials travel only over the
binary's output pipe to this process; nothing is written to disk or put in
the environment.

Hosts behind the app's jump hosts are reached through loopback tunnels the
binary opens (:func:`tunnels`), for their SSH port and any other device
port a script names; :func:`endpoint` says where to connect for a port of
a host, tunnelled or not. The Nornir plugin opens them itself.

The Nornir inventory plugin is :class:`enodix.nornir.EnodixInventory`
(registered as ``EnodixInventory``); it needs Nornir, which this package
does not install.

Run by the app as a script job, a script finds its workspace in
``ENODIX_WORKSPACE`` (the default of every ``workspace`` argument here), and
the binary shows it only the job's hosts and hands over only their logins.
Such a script can also drive the sessions open in the app that the user
grants it for that run: :func:`session` (``enodix.session("r1")``) gives a
:class:`Session` to ``send`` to, ``read`` and ``expect`` from.
"""

from __future__ import annotations

import os
from os import PathLike, fspath
from typing import Any, Dict, Iterable, List, Mapping, Optional, Union

from ._algorithms import disabled_algorithms
from ._cli import (
    EXIT_FAILED,
    EXIT_NOT_KEPT,
    EXIT_NOT_RUN,
    EXIT_OK,
    EXIT_SKIPPED,
    EXIT_TIMED_OUT,
    EXIT_USAGE,
    CliFailed,
    CliNotFound,
    EnodixError,
    VersionWarning,
    default_location,
    find_cli,
    option,
    run,
    values,
)
from ._session import Session, SessionTimedOut, granted_sessions, session, sessions
from ._tunnel import Endpoint, Tunnels, Unreachable, endpoint, host_key_options, ports_of

try:
    from ._build import VERSION as __version__
except ImportError:  # the source tree
    __version__ = "0+source"

__all__ = [
    "EXIT_FAILED",
    "EXIT_NOT_KEPT",
    "EXIT_NOT_RUN",
    "EXIT_OK",
    "EXIT_SKIPPED",
    "EXIT_TIMED_OUT",
    "EXIT_USAGE",
    "CliFailed",
    "CliNotFound",
    "Endpoint",
    "EnodixError",
    "LoginsRefused",
    "Session",
    "SessionTimedOut",
    "Tunnels",
    "Unreachable",
    "VersionWarning",
    "credentials",
    "default_location",
    "disabled_algorithms",
    "endpoint",
    "job_workspace",
    "find_cli",
    "granted_sessions",
    "host_credentials",
    "host_key_options",
    "inventory",
    "secret",
    "session",
    "sessions",
    "tunnels",
]

Folder = Union[str, "PathLike[str]"]

#: The variable the app sets for a script job: the workspace folder.
WORKSPACE_VARIABLE = "ENODIX_WORKSPACE"


def job_workspace() -> Optional[str]:
    """The workspace folder of the script job this script runs in (the app
    sets ``ENODIX_WORKSPACE``), or ``None`` when it was not started by one."""
    return os.environ.get(WORKSPACE_VARIABLE) or None


def _workspace(workspace: Optional[Folder]) -> str:
    if workspace is not None:
        return fspath(workspace)
    found = job_workspace()
    if found is None:
        raise EnodixError(
            "no workspace given: pass the workspace folder (it is only known by itself "
            f"in a script job, which sets {WORKSPACE_VARIABLE})"
        )
    return found


def inventory(
    workspace: Optional[Folder] = None,
    *,
    folder: Optional[str] = None,
    filter: Optional[str] = None,
    hosts: Optional[Iterable[str]] = None,
) -> Dict[str, Any]:
    """The workspace's resolved inventory, as the binary exports it
    (``enodix-cli inventory``, format 1): every host with the settings
    that apply to it, its jump hosts, folders, tags and custom fields; no
    secrets. Limit it to one of: the hosts in ``folder`` and below, those
    of the saved filter ``filter``, or the host ids in ``hosts``. In a
    script job, only the job's hosts are ever given, and ``workspace``
    defaults to the job's."""
    return run(["inventory", *_workspace_and_limit(workspace, folder, filter, hosts)])


def _workspace_and_limit(
    workspace: Optional[Folder],
    folder: Optional[str],
    filter: Optional[str],
    hosts: Optional[Iterable[str]],
) -> List[str]:
    """``<workspace> [limit]`` for ``inventory`` and ``tunnel``; the limit
    options first and the workspace after ``--`` when its name starts with
    ``-``."""
    root = _workspace(workspace)
    limit = _limit(folder, filter, hosts)
    if root.startswith("-"):
        return [*limit, *values(root)]
    return [root, *limit]


def _limit(folder: Optional[str], filter: Optional[str], hosts: Optional[Iterable[str]]) -> List[str]:
    """The binary's limit options (``--folder=<value>`` for a value that
    starts with ``-``)."""
    args: List[str] = []
    host_ids = [hosts] if isinstance(hosts, str) else list(hosts or [])
    given = [name for name, value in (("folder", folder), ("filter", filter)) if value is not None]
    if host_ids:
        given.append("hosts")
    if len(given) > 1:
        raise ValueError(f"give only one of folder, filter and hosts, not {' and '.join(given)}")
    if folder is not None:
        args += option("--folder", folder)
    if filter is not None:
        args += option("--filter", filter)
    for host in host_ids:
        args += option("--host", host)
    return args


def tunnels(
    workspace: Optional[Folder] = None,
    *,
    folder: Optional[str] = None,
    filter: Optional[str] = None,
    hosts: Optional[Iterable[str]] = None,
    ports: Optional[Iterable[int]] = None,
    legacy_login: bool = False,
) -> Tunnels:
    """Loopback tunnels to the hosts behind jump hosts among those
    :func:`inventory` gives with the same limit (``enodix-cli tunnel``):
    each jump chain is connected as the app would, with the jump hosts'
    stored logins and the host keys the app trusts, and nothing is asked.
    The result's ``hosts`` maps each such host id to where to connect
    instead (``address`` ``127.0.0.1``, ``port``) with a ``known_hosts``
    file of the device's trusted keys, or to an ``error`` saying why it is
    not tunnelled. ``ports`` are other device ports to carry for every
    such host (``[830, 443]``: NETCONF, an HTTPS API); each tunnelled
    host's entry then has ``extra_ports``, device port -> loopback port.
    :func:`endpoint` answers where to connect for any host and port. They
    stay open until closed or this process ends.

    ``legacy_login`` is for devices whose outdated algorithms the Python
    libraries no longer have: each host with legacy crypto on (the export's
    ``legacy_login``) gets a tunnel too, however it is reached, that logs in
    to the device itself, with the host's stored login and the host keys the
    app trusts. Connect there with :meth:`Tunnels.login` instead of the
    device's login. ``Tunnels.legacy_login_errors`` says why a host has none.
    An older ``enodix-cli`` refuses the option."""
    named = ports_of(ports)
    return Tunnels(_workspace_and_limit(workspace, folder, filter, hosts), named, legacy_login)


def credentials(workspace: Optional[Folder], host: str) -> Dict[str, Any]:
    """The login of the credential profile the host ``host`` (a host id)
    uses (``enodix-cli credentials``, format 1): ``username``, ``auth``
    (``{"kind": "password", "password"}``, ``{"kind": "private_key",
    "key_file", "passphrase"}`` or ``{"kind": "agent"}``) and
    ``enable_secret``. From the running app, else the store itself (the
    vault asks for its master password on the terminal). ``None`` is the
    script job's workspace; a job hands over only its hosts' logins."""
    return run(["credentials", *values(_workspace(workspace), host)])


def secret(workspace: Optional[Folder], name: str) -> str:
    """The value of the workspace's named secret ``name``, from the
    running app or the store, as :func:`credentials`."""
    return run(["secret", *values(_workspace(workspace), name)])["value"]


#: The most characters of host ids one ``enodix-cli credentials --host``
#: run is given (a Windows command line holds at most 32767): more hosts
#: are asked in several runs, each host still checked by itself.
_MOST_ID_CHARACTERS = 8000


class LoginsRefused(EnodixError):
    """Hosts whose login was refused by their own check: a host file this
    computer has not seen, a changed address, port, proxy, way or profile
    (they wait for a yes in the app or with ``enodix-cli logins accept``),
    a profile that is not set up here... ``refused`` maps each such host id
    to the binary's reason."""

    def __init__(self, message: str, refused: Mapping[str, str]) -> None:
        super().__init__(message)
        self.refused: Dict[str, str] = dict(refused)


def host_credentials(workspace: Optional[Folder], hosts: Iterable[str]) -> Dict[str, Dict[str, Any]]:
    """Each host's answer, by host id as the binary writes it (``/``
    between folders, a ``\\`` given is taken as ``/``): ``{"login": <as
    credentials gives it>, "refused": None}``, or ``{"login": None,
    "refused": <why>}``. Every host is checked by itself, as
    :func:`credentials` checks it (its own login place, way, profile and
    proxy), in as few runs of the binary as the command line allows
    (``enodix-cli credentials <ws> --host <id>...``): one question in the
    app, one master password per run. A refused host does not stop the
    others. An unknown host, a host outside the script job's, or a store
    that cannot be read (the app said no, its vault locked) raises
    :class:`CliFailed`.

    With a binary older than that form (it exits 2), each host is asked in
    a run of its own, still checked by itself; the first answer that is
    not a refusal of that host raises :class:`CliFailed` at once, and no
    further host is asked."""
    root = _workspace(workspace)
    given = [hosts] if isinstance(hosts, str) else hosts
    ids = list(dict.fromkeys(_canonical(host) for host in given))
    answers: Dict[str, Dict[str, Any]] = {}
    for batch in _batches(ids):
        try:
            printed = run(["credentials", *_workspace_and_hosts(root, batch)])
        except CliFailed as error:
            if error.status != EXIT_USAGE:
                raise
            # A binary older than the batched form: one run per host, each
            # still checked by itself.
            return _one_by_one(root, ids)
        for entry in printed["hosts"]:
            answers[entry["host"]] = {"login": entry["login"], "refused": entry["refused"]}
    return answers


def _canonical(host: str) -> str:
    """A host id as the binary writes it: ``/`` between folders."""
    return host.replace("\\", "/")


def _batches(ids: List[str]) -> List[List[str]]:
    batches: List[List[str]] = []
    size = _MOST_ID_CHARACTERS
    for host in ids:
        if size + len(host) > _MOST_ID_CHARACTERS and (not batches or batches[-1]):
            batches.append([])
            size = 0
        batches[-1].append(host)
        size += len(host) + 10
    return batches


def _workspace_and_hosts(root: str, ids: List[str]) -> List[str]:
    limit = [part for host in ids for part in option("--host", host)]
    if root.startswith("-"):
        return [*limit, *values(root)]
    return [root, *limit]


#: What the one-host form says, in its versions since #343, when the check
#: of that host refuses it (``ProfileError``): a profile not set up here,
#: none at all, a login that waits for a yes, a folder not approved, no
#: serial port. Any other failure (an unknown host, one outside the job,
#: a store that cannot be read) is none of these.
_REFUSALS = (
    "is not set up on this computer",
    "has no credential profile",
    "is new on this computer",
    "logins accept",
    "confirm it in the app",
    "this folder is not approved",
    "has no serial port set",
)
#: Said when the store failed for this host: never a refusal of the host.
_STORE_FAILED = "the credential store failed"


def _refusal(error: CliFailed) -> bool:
    """Whether the one-host form refused this host by its own check."""
    said = str(error)
    if error.status != EXIT_FAILED or _STORE_FAILED in said:
        return False
    return any(marker in said for marker in _REFUSALS)


def _one_by_one(root: str, ids: List[str]) -> Dict[str, Dict[str, Any]]:
    answers: Dict[str, Dict[str, Any]] = {}
    for host in ids:
        try:
            answers[host] = {"login": credentials(root, host), "refused": None}
        except CliFailed as error:
            if not _refusal(error):
                raise
            answers[host] = {"login": None, "refused": str(error)}
    return answers
