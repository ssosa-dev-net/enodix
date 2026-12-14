"""The SSH agent key an agent profile names (#262), for the libraries a
script logs in with.

An agent profile can name one of the agent's keys (its ``SHA256:``
fingerprint, with or without the prefix, or its comment) and say "only this
key" (``enodix-cli credentials`` hands both over: ``auth["key"]`` and
``auth["only_this_key"]``). The app's own SSH then offers that key alone, or
first: a device that locks an account after a few refused keys (TACACS+) is
not offered the others. This module gives the libraries the same:

- paramiko (Netmiko, and NAPALM's Netmiko-based drivers through
  ``optional_args``) is given the named key as ``pkey``, an agent key that
  signs through the agent; with "only this key" it is given no agent and
  looks for no key files (``allow_agent`` and ``use_keys`` false), so that
  key is the only one offered. Without "only", the agent's keys follow it.
  A profile that names no key gets ``allow_agent`` alone.
- scrapli (its system transport runs OpenSSH) is given, with "only this
  key", the key's public half as ``auth_private_key`` and
  ``IdentitiesOnly=yes``: OpenSSH then asks the agent for that key alone.
- "Only this key" with a key the agent does not hold (or no agent) gives no
  login at all (:class:`AgentKeyRefused`), as the app's own SSH fails, rather
  than one that would offer every other key.

The agent is the one paramiko uses, except that ``SSH_AUTH_SOCK`` naming a
named pipe is taken on Windows too (as the app does; paramiko itself only
knows Pageant and the Windows OpenSSH agent there). The keys are listed once
per :class:`AgentKeys`; each signature opens a connection of its own, so the
threads of a Nornir run never share one. An OpenSSH certificate the agent
holds is never chosen (only plain keys are), so a name that only a
certificate's comment matches picks nothing here, where the app's own SSH
would take the certificate's key: with "only this key" such a host gets no
login (it fails closed).

Only Netmiko, NAPALM's Netmiko-based drivers and scrapli can be held to one
key; with "only this key" every other plugin (NAPALM on junos, iosxr,
iosxr_netconf, nxos or eos over eAPI, ncclient, paramiko) gets no login.
"""

from __future__ import annotations

import atexit
import base64
import hashlib
import os
import shutil
import socket
import sys
import tempfile
import threading
import time
from typing import Any, Dict, List, Mapping, Optional, Tuple

#: The variable naming the SSH agent, as OpenSSH reads it.
SSH_AUTH_SOCK = "SSH_AUTH_SOCK"

#: How often opening a busy named pipe is tried (0.1 s apart).
_PIPE_TRIES = 50

#: The options of a login that uses the agent as a whole (no key named).
#: Not ``use_keys``: Netmiko takes it for "a key file is given" and refuses
#: to start without one.
_WHOLE_AGENT = {"allow_agent": True}


class AgentKeyRefused(Exception):
    """An agent profile says "only this key" and the agent does not hold
    that key (or cannot be reached): no login is given."""


def fingerprint(blob: bytes) -> str:
    """The ``SHA256:`` fingerprint of a public key's wire blob, as
    ``ssh-keygen -l`` and the app show it."""
    digest = base64.b64encode(hashlib.sha256(blob).digest()).decode("ascii")
    return "SHA256:" + digest.rstrip("=")


def _key_type(blob: bytes) -> str:
    """The key type a wire blob starts with (``ssh-ed25519``, ...)."""
    if len(blob) < 4:
        return ""
    length = int.from_bytes(blob[:4], "big")
    return blob[4 : 4 + length].decode("ascii", "replace")


def choose(name: str, keys: List[Tuple[bytes, str]]) -> Optional[Tuple[bytes, str]]:
    """The key ``name`` names among ``keys`` (wire blob, comment), as the
    app resolves it: the first with that fingerprint (``SHA256:`` optional),
    else the first with that comment. Certificates are not chosen."""
    wanted = name.strip()
    if not wanted:
        return None
    plain = [(blob, comment) for blob, comment in keys if not _key_type(blob).endswith("-cert-v01@openssh.com")]
    for blob, comment in plain:
        listed = fingerprint(blob)
        if wanted in (listed, listed[len("SHA256:") :]):
            return blob, comment
    for blob, comment in plain:
        if comment and comment == wanted:
            return blob, comment
    return None


def _is_named_pipe(path: str) -> bool:
    return path.replace("/", "\\").lower().startswith("\\\\.\\pipe\\")


class _PipeConnection:
    """A connection to an agent on a Windows named pipe (as paramiko's
    connection to the Windows OpenSSH agent, at another pipe)."""

    def __init__(self, path: str) -> None:
        for _ in range(_PIPE_TRIES):
            try:
                self._pipe = os.open(path, os.O_RDWR | getattr(os, "O_BINARY", 0))
                return
            except OSError as error:
                # 22: the agent has not let go of the last client yet.
                if error.errno != 22:
                    raise
            time.sleep(0.1)
        raise OSError(f"the SSH agent at {path} is busy")

    def send(self, data: bytes) -> int:
        return os.write(self._pipe, data)

    def recv(self, n: int) -> bytes:
        return os.read(self._pipe, n)

    def close(self) -> None:
        os.close(self._pipe)


def _connection() -> Any:
    """A connection to the agent, or ``None`` if none runs."""
    path = os.environ.get(SSH_AUTH_SOCK, "")
    if sys.platform == "win32" and path and _is_named_pipe(path):
        try:
            return _PipeConnection(path)
        except OSError:
            return None
    if sys.platform != "win32" and path:
        conn = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)  # type: ignore[attr-defined]
        try:
            conn.connect(path)
        except OSError:
            conn.close()
            return None
        return conn
    from paramiko.agent import get_agent_connection

    return get_agent_connection()


def _open_agent() -> Any:
    """A paramiko agent client over :func:`_connection` (it holds no keys
    when no agent runs). Close it with ``close()``."""
    from paramiko.agent import AgentSSH

    class _Agent(AgentSSH):
        def __init__(self) -> None:
            super().__init__()
            conn = _connection()
            if conn is not None:
                self._connect(conn)

        def close(self) -> None:
            self._close()

    return _Agent()


_KEY_CLASS: Any = None


def _agent_key_class() -> Any:
    """The paramiko key class for a named agent key (made once: paramiko is
    imported only when a profile names a key)."""
    global _KEY_CLASS
    if _KEY_CLASS is None:
        from paramiko.agent import AgentKey
        from paramiko.ssh_exception import SSHException

        class NamedAgentKey(AgentKey):
            """The agent key a profile names: the agent signs with it, over
            a connection opened for each signature."""

            def __init__(self, blob: bytes, comment: str) -> None:
                super().__init__(None, blob, comment)

            def sign_ssh_data(self, data: bytes, algorithm: Optional[str] = None) -> Any:
                agent = _open_agent()
                try:
                    if not any(key.blob == self.blob for key in agent.get_keys()):
                        raise SSHException(
                            f"the SSH agent no longer holds the key {fingerprint(self.blob)}"
                        )
                    return AgentKey(agent, self.blob, self.comment).sign_ssh_data(data, algorithm)
                finally:
                    agent.close()

            def __repr__(self) -> str:
                return f"<agent key {fingerprint(self.blob)}>"

        _KEY_CLASS = NamedAgentKey
    return _KEY_CLASS


_FOLDER: Optional[str] = None
_FOLDER_LOCK = threading.Lock()


def _public_file(blob: bytes) -> str:
    """A file holding the key's public half (OpenSSH's one-line form), in a
    folder of this process's removed when it ends."""
    global _FOLDER
    with _FOLDER_LOCK:
        if _FOLDER is None:
            _FOLDER = tempfile.mkdtemp(prefix="enodix-agent-keys-")
            atexit.register(shutil.rmtree, _FOLDER, True)
        name = hashlib.sha256(blob).hexdigest()[:32] + ".pub"
        path = os.path.join(_FOLDER, name)
        if not os.path.exists(path):
            line = f"{_key_type(blob)} {base64.b64encode(blob).decode('ascii')}\n"
            with open(path, "w", encoding="ascii") as file:
                file.write(line)
        return path


class AgentKeys:
    """The keys the agent holds, listed when first asked and kept."""

    def __init__(self) -> None:
        self._keys: Optional[List[Tuple[bytes, str]]] = None
        self._lock = threading.Lock()

    def listed(self) -> List[Tuple[bytes, str]]:
        """Each key's wire blob and comment, in the agent's order (none
        when no agent runs)."""
        with self._lock:
            if self._keys is None:
                agent = _open_agent()
                try:
                    self._keys = [(key.blob, key.comment) for key in agent.get_keys()]
                finally:
                    agent.close()
            return self._keys


def login_options(auth: Mapping[str, Any], keys: Optional[AgentKeys] = None) -> Dict[str, Dict[str, Any]]:
    """The login options of an agent login ``auth`` (``{"kind": "agent"}``,
    with ``key`` and ``only_this_key`` when the profile names a key) for
    ``paramiko`` (Netmiko's and NAPALM's arguments) and ``scrapli``. Raises
    :class:`AgentKeyRefused` for "only this key" when the agent does not
    hold the key."""
    name = (auth.get("key") or "").strip()
    only = bool(auth.get("only_this_key"))
    if not name:
        return {"paramiko": dict(_WHOLE_AGENT), "scrapli": {}}
    try:
        listed = (keys or AgentKeys()).listed()
    except ImportError as error:
        if only:
            raise AgentKeyRefused(
                f"the profile allows only the agent key {name}, and paramiko, which picks it, "
                f"is not installed ({error})"
            ) from None
        return {"paramiko": dict(_WHOLE_AGENT), "scrapli": {}}
    except Exception as error:
        if only:
            raise AgentKeyRefused(f"the SSH agent could not be asked for the key {name}: {error}") from None
        return {"paramiko": dict(_WHOLE_AGENT), "scrapli": {}}
    chosen = choose(name, listed)
    if chosen is None:
        if only:
            raise AgentKeyRefused(
                f"the SSH agent holds no key named {name}, the only key the profile allows"
            )
        return {"paramiko": dict(_WHOLE_AGENT), "scrapli": {}}
    blob, comment = chosen
    key = _agent_key_class()(blob, comment)
    if not only:
        return {"paramiko": {"pkey": key, "allow_agent": True}, "scrapli": {}}
    return {
        "paramiko": {"pkey": key, "use_keys": False, "allow_agent": False},
        "scrapli": {
            "auth_private_key": _public_file(blob),
            "transport_options": {"open_cmd": ["-o", "IdentitiesOnly=yes"]},
        },
    }
