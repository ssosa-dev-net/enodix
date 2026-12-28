"""Finding and running the headless binary, the package's only way to the
workspace and the credential store."""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import threading
import warnings
from pathlib import Path
from typing import Any, List, Optional, Sequence, Set

try:
    from . import _build  # written into the wheel by scripts/build-wheel.mjs
except ImportError:  # the source tree, not an installed wheel
    _build = None  # type: ignore[assignment]

#: The variable naming the binary (the app sets it for scripts it starts).
CLI_VARIABLE = "ENODIX_CLI"
#: The binary's name, without ``.exe``.
CLI_NAME: str = getattr(_build, "CLI_NAME", "enodix-cli")
#: The app's name, as the installer names its folder (``None`` in the
#: source tree, which then has no default location).
PRODUCT_NAME: Optional[str] = getattr(_build, "PRODUCT_NAME", None)
#: The version of the binary's JSON this package reads.
FORMAT = 1
#: This package's version as the wheel has it (``None`` in the source tree,
#: which is never compared with the binary's).
PACKAGE_VERSION: Optional[str] = getattr(_build, "VERSION", None)
#: Ends the binary's options: what follows is a value even when it starts
#: with ``-``. Passed only when a value needs it, so that a binary older
#: than ``--`` still runs every command line it understood.
END_OF_OPTIONS = "--"

#: Put before the command: the binary reads the approval of the user's
#: earlier yes from the first line of its standard input, and prints the
#: one the app hands out as the JSON's ``approval``.
APPROVAL_OPTION = "--approval-from-stdin"
#: The variable a script job's processes find the job's token in: they ask
#: with it, never with an approval.
AGENT_TOKEN_VARIABLE = "ENODIX_AGENT_TOKEN"
#: Put before the command in the package's own tests only: the binary then
#: honours their keychain prefix (``ENODIX_KEYCHAIN_PREFIX``), which it
#: ignores otherwise.
TEST_RUN_OPTION = "--test-run"
#: Set by the package's tests (never from the environment): every run of
#: the binary is a test run (:data:`TEST_RUN_OPTION`).
_TEST_RUN = False
#: The commands that read credentials (the others never ask the app).
_ASKING_COMMANDS = frozenset({"credentials", "secret", "tunnel"})

#: The approval the app handed out for the user's yes (#95), kept in this
#: process's memory only: never in the environment, an argument or a file.
#: Each run of the binary gets it on its standard input.
_APPROVAL: Optional[str] = None
#: Whether a command that reads credentials has been answered with no
#: approval (no app running, or nothing to ask): runs need not wait for
#: each other any more.
_SETTLED = False
_APPROVAL_LOCK = threading.Lock()
#: Held by a run that may be asked, while no approval is held: the runs of
#: a script (Nornir's threads) ask the user once, not each at the same time.
_ASKING = threading.Lock()

#: The binaries whose version was compared with the package's already.
_COMPARED: Set[str] = set()
_COMPARED_LOCK = threading.Lock()


class EnodixError(Exception):
    """Something the headless binary could not do, or that went wrong
    talking to it. The message says why."""


class CliNotFound(EnodixError):
    """The headless binary is in none of the places looked at."""


class VersionWarning(UserWarning):
    """The headless binary is another version than this package: it was
    left behind when the app was upgraded (or the other way round). Things
    may still work; the message says what to install."""


#: The headless binary's exit statuses. ``run`` and ``backup`` use the
#: first six, ``session expect`` :data:`EXIT_TIMED_OUT`; the other commands
#: only the first three.
EXIT_OK = 0
#: Refused or failed (for ``run`` and ``backup``: a host failed or was
#: cancelled, nothing could run, the git store failed, the digest differs).
EXIT_FAILED = 1
#: A command line the binary does not understand.
EXIT_USAGE = 2
#: ``run`` or ``backup``: every host that ran finished, but hosts were left
#: out (skipped); ``--allow-skipped`` makes it ``EXIT_OK``.
EXIT_SKIPPED = 3
#: ``run`` or ``backup``: every host that ran finished, but the run could
#: not be kept whole with the app's runs.
EXIT_NOT_KEPT = 4
#: ``run`` or ``backup`` with ``--scheduled``: nothing ran (the logins are in
#: the vault, none can be read, the digest differs, it started too late
#: (``--due``), or it could not be planned or started); the app's runs list
#: it as a run that did not run.
EXIT_NOT_RUN = 5
#: ``session expect``: the pattern did not show within the timeout.
EXIT_TIMED_OUT = 6

#: What each exit status means, as :attr:`CliFailed.kind` names it.
_KINDS = {
    EXIT_FAILED: "failed",
    EXIT_USAGE: "usage",
    EXIT_SKIPPED: "skipped",
    EXIT_NOT_KEPT: "not_kept",
    EXIT_NOT_RUN: "not_run",
    EXIT_TIMED_OUT: "timed_out",
}


class CliFailed(EnodixError):
    """The headless binary refused or failed. ``status`` is its exit
    status, ``reason`` what it said, ``kind`` what the status means:
    ``"failed"``, ``"usage"``, ``"skipped"`` (hosts left out of a run whose
    other hosts finished), ``"not_kept"`` (a run that finished but could
    not be kept whole), ``"not_run"``, ``"timed_out"`` (an ``expect`` that
    waited in vain) or ``"unknown"`` (a status this package does not
    know)."""

    def __init__(self, message: str, status: int, reason: str) -> None:
        super().__init__(message)
        self.status = status
        self.reason = reason

    @property
    def kind(self) -> str:
        return _KINDS.get(self.status, "unknown")


def _executable(name: str) -> str:
    return f"{name}.exe" if sys.platform == "win32" else name


def default_location() -> Optional[Path]:
    """Where the installer puts the binary: on Windows, beside the app in
    ``%LOCALAPPDATA%\\<app name>`` (the per-user install). ``None``
    elsewhere, where the binary is looked for on ``PATH`` (the Linux
    packages install it in ``/usr/bin``; the AppImage needs ``ENODIX_CLI``)."""
    if sys.platform != "win32" or PRODUCT_NAME is None:
        return None
    local = os.environ.get("LOCALAPPDATA")
    if not local:
        return None
    return Path(local) / PRODUCT_NAME / _executable(CLI_NAME)


def _on_path(file_name: str) -> Optional[Path]:
    """The program ``file_name`` in the first ``PATH`` folder that has it,
    never in the current folder. A script job runs in the workspace's folder,
    and on Windows ``shutil.which`` looks in the current folder first (and,
    before Python 3.12, even when given a path): a shared workspace could
    put its own ``enodix-cli.exe`` there. Only the binary's own name is
    looked for, not ``.bat`` or ``.cmd``."""
    here = os.path.normcase(os.path.abspath(os.curdir))
    for folder in os.environ.get("PATH", os.defpath).split(os.pathsep):
        folder = folder.strip().strip('"')
        if not folder or folder == os.curdir:
            continue
        if os.path.normcase(os.path.abspath(folder)) == here:
            continue
        candidate = Path(folder) / file_name
        if candidate.is_file() and (sys.platform == "win32" or os.access(candidate, os.X_OK)):
            return candidate
    return None


def find_cli() -> Path:
    """The headless binary: ``ENODIX_CLI`` if set, else the default
    install location, else ``PATH``. Raises :class:`CliNotFound` saying
    where it looked."""
    configured = os.environ.get(CLI_VARIABLE, "").strip()
    if configured:
        path = Path(configured)
        if path.is_file():
            return path
        raise CliNotFound(
            f"{CLI_VARIABLE} is set to {configured}, which is not a file: "
            f"point it at {_executable(CLI_NAME)}"
        )
    tried = [f"{CLI_VARIABLE} (not set)"]
    default = default_location()
    if default is not None:
        if default.is_file():
            return default
        tried.append(str(default))
    found = _on_path(_executable(CLI_NAME))
    if found is not None:
        return found
    tried.append(f"{CLI_NAME} on PATH")
    app = PRODUCT_NAME or "the app"
    raise CliNotFound(
        f"cannot find {_executable(CLI_NAME)}, the headless binary that comes "
        f"with {app} (looked at: {'; '.join(tried)}). Set {CLI_VARIABLE} to its "
        f"path: it is installed beside the app."
    )


def python_version(version: str) -> str:
    """An app version as Python writes it (PEP 440, as the wheel is named:
    ``1.2.3-beta.1`` -> ``1.2.3b1``, build details dropped)."""
    match = re.fullmatch(r"(\d+\.\d+\.\d+)(?:-(alpha|beta|rc)\.(\d+))?(?:\+[0-9A-Za-z.-]+)?", version)
    if not match:
        return version
    release, stage, number = match.groups()
    short = {"alpha": "a", "beta": "b", "rc": "rc"}
    return f"{release}{short[stage]}{number}" if stage else release


def compare_version(cli: Path) -> None:
    """Warns (:class:`VersionWarning`, once per binary and process) when the
    binary's version (``--version``) is not this package's. Nothing is
    refused: the JSON format is what decides whether they understand each
    other. Says nothing when either version cannot be told (the source
    tree, a binary that does not answer)."""
    if PACKAGE_VERSION is None:
        return
    with _COMPARED_LOCK:
        if str(cli) in _COMPARED:
            return
        _COMPARED.add(str(cli))
    try:
        done = subprocess.run(
            [str(cli), "--version"],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            timeout=30,
            check=False,
        )
    except (OSError, subprocess.SubprocessError):
        return
    words = done.stdout.decode("utf-8", errors="replace").split()
    if done.returncode != 0 or len(words) < 2:
        return
    binary = python_version(words[1])
    if binary == PACKAGE_VERSION:
        return
    app = PRODUCT_NAME or "the app"
    warnings.warn(
        VersionWarning(
            f"{cli} is version {binary} of {app}'s headless binary, and this enodix "
            f"package is version {PACKAGE_VERSION}: install the package that ships with "
            f"the app (pip install the wheel in the python folder beside it), or point "
            f"{CLI_VARIABLE} at the binary of this package's version"
        ),
        stacklevel=4,
    )


def values(*given: str) -> List[str]:
    """Values for the binary's command line (a workspace folder, a host id, a
    secret's name), behind ``--`` if one of them starts with ``-``."""
    if any(value.startswith("-") for value in given):
        return [END_OF_OPTIONS, *given]
    return list(given)


def option(name: str, value: str) -> List[str]:
    """An option and its value, as ``--name=<value>`` when the value starts
    with ``-``."""
    if value.startswith("-"):
        return [f"{name}={value}"]
    return [name, value]


def in_a_job() -> bool:
    """Whether this runs in one of the app's script jobs: its processes ask
    with the job's token, never with an approval."""
    return bool(os.environ.get(AGENT_TOKEN_VARIABLE, "").strip())


def leading_options(job: bool) -> List[str]:
    """What goes before the command: :data:`TEST_RUN_OPTION` in the
    package's tests, then :data:`APPROVAL_OPTION` outside a script job."""
    options = [TEST_RUN_OPTION] if _TEST_RUN else []
    if not job:
        options.append(APPROVAL_OPTION)
    return options


def approval_line() -> bytes:
    """What the binary reads on its standard input after
    :data:`APPROVAL_OPTION`: the approval held, or an empty line."""
    with _APPROVAL_LOCK:
        held = _APPROVAL
    return f"{held or ''}\n".encode("ascii")


def keep_approval(answer: Any) -> None:
    """Takes the approval out of the binary's ``answer`` and keeps it, for
    the next runs: a script never sees it."""
    global _APPROVAL
    if not isinstance(answer, dict):
        return
    given = answer.pop("approval", None)
    if isinstance(given, str) and given:
        with _APPROVAL_LOCK:
            _APPROVAL = given


def _settle(args: Sequence[str]) -> None:
    global _SETTLED
    if args and args[0] in _ASKING_COMMANDS:
        with _APPROVAL_LOCK:
            if _APPROVAL is None:
                _SETTLED = True


def _may_ask(args: Sequence[str]) -> bool:
    """Whether running ``args`` may put a question to the user that a run
    beside it would put too."""
    if in_a_job() or not args or args[0] not in _ASKING_COMMANDS:
        return False
    with _APPROVAL_LOCK:
        return _APPROVAL is None and not _SETTLED


def run(args: Sequence[str], stdin: Optional[bytes] = None) -> Any:
    """Runs the binary with ``args`` and returns the JSON it printed.

    The terminal stays the binary's: with the app's vault locked or closed
    it asks for the master password there, hidden, never through this
    process. What it prints goes nowhere but the returned value.

    Outside a script job, the binary gets the approval of the user's
    earlier yes on its standard input (:data:`APPROVAL_OPTION`), and the
    one the app hands out is kept here, in memory only. While none is held,
    the runs that read credentials go one at a time, so that the user is
    asked once.

    ``stdin`` is more for its standard input (the text ``session send``
    types), after the approval line outside a script job."""
    if _may_ask(args):
        with _ASKING:
            return _run(args, stdin)
    return _run(args, stdin)


def failure(reason: str, status: int) -> CliFailed:
    """What the binary's ``reason`` and exit status are raised as."""
    prefix = f"{CLI_NAME}: error: "
    said = " ".join(line.removeprefix(prefix) for line in reason.splitlines())
    return CliFailed(said or f"it exited with status {status}", status, reason)


def _run(args: Sequence[str], stdin: Optional[bytes] = None) -> Any:
    cli = find_cli()
    compare_version(cli)
    job = in_a_job()
    command = [str(cli), *leading_options(job), *args]
    try:
        done = subprocess.run(
            command,
            input=stdin if job else approval_line() + (stdin or b""),
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            check=False,
        )
    except OSError as error:
        raise EnodixError(f"cannot start {cli}: {error}") from error
    reason = done.stderr.decode("utf-8", errors="replace").strip()
    if done.returncode != 0:
        raise failure(reason, done.returncode)
    try:
        answer = json.loads(done.stdout.decode("utf-8"))
    except ValueError as error:
        raise EnodixError(f"{cli} printed something that is not JSON: {error}") from None
    if not isinstance(answer, dict) or answer.get("format") != FORMAT:
        found = answer.get("format") if isinstance(answer, dict) else None
        raise EnodixError(
            f"{cli} speaks format {found}, this package reads format {FORMAT}: "
            "install the package that ships with that version of the app"
        )
    if not job:
        keep_approval(answer)
        _settle(args)
    return answer
