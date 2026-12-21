"""Live sessions of the running app, driven by a script it runs as a job
(``enodix-cli session``, #161).

The user grants them, in the app, for one run of the script: nothing is
reachable before, and a grant ends when the run ends, the session closes or
reconnects, or the user takes it back (typing or pasting into the session,
sending a break or starting a snippet's steps there do too). What the
script types goes through the same checks as a paste: the command guard,
the production question, the paste settings; a line with a control
character is refused, and the multi-send group never gets it.
"""

from __future__ import annotations

from typing import Any, Dict, List, Optional

from ._cli import EXIT_TIMED_OUT, CliFailed, EnodixError, in_a_job, run, values

#: What ``expect`` waits for unless told otherwise, as the binary has it.
DEFAULT_TIMEOUT = 30.0


class SessionTimedOut(CliFailed):
    """:meth:`Session.expect` waited its whole timeout and the pattern did
    not show. What did show is still there for the next :meth:`Session.read`
    or :meth:`Session.expect`."""


def _check_job() -> None:
    if not in_a_job():
        raise EnodixError(
            "a script drives the app's open sessions only when the app runs it as a "
            "script job (there is no job's token here)"
        )


def _call(args: List[str], text: Optional[str] = None) -> Dict[str, Any]:
    _check_job()
    stdin = None if text is None else text.encode("utf-8")
    try:
        answer = run(["session", *args], stdin=stdin)
    except CliFailed as error:
        if error.status == EXIT_TIMED_OUT:
            raise SessionTimedOut(str(error), error.status, error.reason) from None
        raise
    if not isinstance(answer, dict):
        raise EnodixError("the binary's answer is not an object")
    return answer


class Session:
    """One session open in the app that the user let this run drive.

    ``id`` is the app's number for it, ``name`` its tab's name, ``host``
    the workspace host id it goes to (or ``None``), ``environment`` the
    host's (``"production"``...) and ``ended`` why the grant ended, or
    ``None`` while it holds (as last listed). ``dropped`` says whether the
    last :meth:`read` or :meth:`expect` lost output that came while nobody
    read (more than 1 MiB)."""

    def __init__(self, entry: Dict[str, Any]) -> None:
        self.id: int = int(entry["session"])
        self.name: str = entry.get("name", "")
        self.host: Optional[str] = entry.get("host")
        self.environment: Optional[str] = entry.get("environment")
        self.ended: Optional[str] = entry.get("ended")
        self.dropped = False

    def __repr__(self) -> str:
        state = f", ended={self.ended!r}" if self.ended else ""
        return f"Session(id={self.id}, name={self.name!r}, host={self.host!r}{state})"

    def send(self, text: str, *, enter: bool = True) -> int:
        """Types ``text`` into the session, each line followed by Enter (the
        last too, unless ``enter`` is false), and returns how many lines
        went. It goes as a paste of it would: on a production host the user
        sees the text in the app and confirms it first, every time, with its
        Enter or without. The command guard and that question look at the
        whole line the device runs, with what an earlier ``send`` left on it
        without Enter. At most 32 KiB (UTF-8) go in one send, and in one
        line built over several. The text travels on the binary's standard
        input, never its command line.

        Raises :class:`~enodix.CliFailed` when it is refused. Nothing was
        sent when it is refused before the first line goes (a line with a
        control character, text too long, the grant ended, the session in
        the multi-send group, the user said no). When the session stops
        taking the lines part way (the user takes it back, snippet steps
        start there, the session closes), the message says how many of them
        went (``r1 stopped taking the lines after 2 of 5: ...``)."""
        args = ["send", str(self.id)]
        if not enter:
            args.append("--no-enter")
        args.append("-")
        # One line break at the end is the binary's to drop: the text goes
        # exactly as given.
        return int(_call(args, text + "\n")["lines"])

    def read(self) -> str:
        """What the session showed since the last :meth:`read` or
        :meth:`expect` (since the grant, the first time), as plain text."""
        return self._shown(_call(["read", str(self.id)]))

    def expect(self, pattern: str, timeout: Optional[float] = None) -> str:
        """Waits until ``pattern`` shows (plain text, or a regular
        expression between slashes, ``"/r1[>#] ?$/"``) and returns what
        showed up to and including it. Raises :class:`SessionTimedOut`
        after ``timeout`` seconds (30 by default, an hour at most)."""
        args = ["expect"]
        if timeout is not None:
            args += ["--timeout", repr(float(timeout))]
        args += values(str(self.id), pattern)
        return self._shown(_call(args))

    def _shown(self, answer: Dict[str, Any]) -> str:
        self.dropped = bool(answer.get("dropped"))
        return str(answer["text"])


def _sessions(answer: Dict[str, Any]) -> List[Session]:
    return [Session(entry) for entry in answer["sessions"]]


def sessions(*hosts: str) -> List[Session]:
    """Asks the user, in the app, to let this run drive the open sessions
    of ``hosts`` (a host's name or id; none: any session of the job's
    workspace), waits for the answer, and returns the sessions it holds
    among them. Raises :class:`~enodix.CliFailed` when there is none to
    offer or the user says no (after which this run asks no more)."""
    return _sessions(_call(["ask", *values(*hosts)]))


def session(host: str) -> Session:
    """The one session of ``host`` this run drives: :func:`sessions` for
    that host, the first if the user granted several."""
    granted = sessions(host)
    if not granted:
        raise EnodixError(f"no session of {host} was granted")
    return granted[0]


def granted_sessions() -> List[Session]:
    """The sessions this run was granted, those whose grant ended too
    (with ``ended`` saying why)."""
    return _sessions(_call(["list"]))
