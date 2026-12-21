"""A script job driving a live session of the app (#161): ``enodix.session``
through the built binary, the app's agent and the core.

``ENODIX_TEST_SCRIPT_APP`` is the core's ``script_sessions_app`` example
(``npm run test:python`` builds it): it plays the running app, with a
session open to a device of its own recorded as one of the workspace's
hosts, and runs a script of the workspace as a script job with this
Python, answering the user's questions itself. The script writes what it
saw as a ``RESULT`` line of its output."""

from __future__ import annotations

import json
import os
import subprocess
import sys
import textwrap
import unittest
from typing import Any, Dict, List
from unittest import mock

import enodix

from support import Workspace, required

HOST = "devices/r-pass.yaml"
SCRIPT = "scripts/drive.py"
#: What the script runs before the calls given: prints the result at the
#: end whatever happens.
PREAMBLE = """\
import json
import enodix

out = {}
def call(name, do):
    try:
        out[name] = do()
    except enodix.SessionTimedOut as error:
        out[name] = {"timed_out": str(error), "kind": error.kind}
    except enodix.EnodixError as error:
        out[name] = {"refused": str(error)}
"""


class OutsideAJob(unittest.TestCase):
    def test_nothing_is_asked_without_a_job(self) -> None:
        with mock.patch.dict(os.environ):
            os.environ.pop("ENODIX_AGENT_TOKEN", None)
            for call in (
                lambda: enodix.session("r1"),
                lambda: enodix.sessions(),
                lambda: enodix.granted_sessions(),
                lambda: enodix.Session({"session": 1}).send("show version"),
                lambda: enodix.Session({"session": 1}).expect("#"),
            ):
                with self.assertRaises(enodix.EnodixError) as raised:
                    call()
                self.assertIn("script job", str(raised.exception))

    def test_a_timeout_is_a_failure_of_its_own(self) -> None:
        timed_out = enodix.SessionTimedOut("waited", enodix.EXIT_TIMED_OUT, "")
        self.assertIsInstance(timed_out, enodix.CliFailed)
        self.assertEqual(timed_out.kind, "timed_out")


class ScriptSessions(unittest.TestCase):
    def setUp(self) -> None:
        required("ENODIX_CLI")
        self.app = required("ENODIX_TEST_SCRIPT_APP")
        self.workspace = Workspace()
        self.addCleanup(self.workspace.close)

    def drive(self, calls: str, *options: str) -> Dict[str, Any]:
        """Runs a script of ``calls`` (after :data:`PREAMBLE`) as a job
        on a live session of ``HOST``; what the app saw, with the script's
        ``result``."""
        script = PREAMBLE + textwrap.dedent(calls) + '\nprint("RESULT " + json.dumps(out))\n'
        self.workspace.write(SCRIPT, script)
        done = subprocess.run(
            [
                self.app,
                str(self.workspace.data),
                str(self.workspace.root),
                HOST,
                SCRIPT,
                sys.executable,
                *options,
            ],
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            encoding="utf-8",
            timeout=170,
            check=False,
        )
        self.assertEqual(done.returncode, 0, done.stderr)
        app = json.loads(done.stdout.strip().splitlines()[-1])
        output = app["output"] or ""
        results = [line for line in output.splitlines() if line.startswith("RESULT ")]
        self.assertEqual(len(results), 1, output)
        app["result"] = json.loads(results[0].removeprefix("RESULT "))
        return app

    def test_a_script_drives_the_session_the_user_grants(self) -> None:
        app = self.drive(
            """
            before = enodix.granted_sessions()
            out["before"] = len(before)
            r1 = enodix.session("r-pass")
            out["session"] = [r1.name, r1.host, r1.ended]
            call("sent", lambda: r1.send("show version"))
            call("shown", lambda: r1.expect("r-pass#", timeout=20))
            call("never", lambda: r1.expect("never-shows", timeout=0.3))
            call("regex", lambda: r1.send("-x", enter=False))
            call("lines", lambda: r1.send("one\\ntwo", enter=False))
            call("read", lambda: r1.read())
            out["listed"] = [s.id == r1.id and s.ended is None for s in enodix.granted_sessions()]
            """
        )
        result = app["result"]
        self.assertEqual(app["state"], "Done", app["output"])
        self.assertEqual(result["before"], 0)
        self.assertEqual(result["session"], ["r-pass", HOST, None])
        self.assertEqual(result["sent"], 1)
        self.assertIn("show version", result["shown"])
        self.assertTrue(result["shown"].endswith("r-pass#"), result["shown"])
        self.assertEqual(result["never"]["kind"], "timed_out")
        self.assertIn("never-shows", result["never"]["timed_out"])
        # A text that starts with "-" is still text.
        self.assertEqual(result["regex"], 1)
        self.assertEqual(result["lines"], 2)
        self.assertIsInstance(result["read"], str)
        self.assertEqual(result["listed"], [True])
        # The user was asked about that session, then about the text of two
        # lines, as a paste of it would ask.
        questions: List[Dict[str, Any]] = app["questions"]
        self.assertEqual(questions[0], {"kind": "grant", "sessions": ["r-pass"]})
        self.assertEqual([(q["kind"], q["lines"]) for q in questions[1:]], [("send", 2)])
        received: str = app["received"]
        self.assertIn("show version\r", received)
        self.assertTrue(received.endswith("-xone\r\ntwo"), repr(received))

    def test_what_a_gate_refuses_is_not_sent(self) -> None:
        app = self.drive(
            """
            r1 = enodix.session("r-pass")
            call("control", lambda: r1.send("show version\\nshow \\x1b[2J"))
            call("then", lambda: r1.send("show clock"))
            """
        )
        result = app["result"]
        self.assertIn("refused", result["control"])
        self.assertIn("line 2", result["control"]["refused"])
        self.assertEqual(result["then"], 1)
        received: str = app["received"]
        self.assertNotIn("show version", received)
        self.assertIn("show clock\r", received)

    def test_on_production_the_user_sees_the_lines_first(self) -> None:
        app = self.drive(
            """
            r1 = enodix.session("r-pass")
            out["environment"] = r1.environment
            call("sent", lambda: r1.send("show clock"))
            """,
            "--production",
        )
        result = app["result"]
        self.assertEqual(result["environment"], "production")
        self.assertEqual(result["sent"], 1)
        # One line, which elsewhere goes unasked (see above).
        questions: List[Dict[str, Any]] = app["questions"]
        self.assertEqual([question["kind"] for question in questions], ["grant", "send"])
        self.assertEqual(questions[1]["lines"], 1)
        self.assertIn("show clock", questions[1]["shown"])
        self.assertIn("show clock\r", app["received"])

    def test_a_command_split_from_its_enter_is_asked_about_whole(self) -> None:
        calls = """
            r1 = enodix.session("r-pass")
            call("start", lambda: r1.send("rel", enter=False))
            call("more", lambda: r1.send("oad", enter=False))
            call("enter", lambda: r1.send(""))
            """
        # On production every send asks, the start of a line too, and the
        # Enter shows the whole line it ends.
        app = self.drive(calls, "--production")
        result = app["result"]
        self.assertEqual([result["start"], result["more"], result["enter"]], [1, 1, 1])
        questions: List[Dict[str, Any]] = app["questions"]
        self.assertEqual(
            [question["kind"] for question in questions], ["grant", "send", "send", "send"]
        )
        self.assertIn("rel", questions[1]["shown"])
        self.assertIn("reload", questions[2]["shown"])
        self.assertIn("reload", questions[3]["shown"])
        self.assertIn("reload\r", app["received"])
        # Elsewhere the start of the line goes unasked; its Enter is asked
        # about as the command guard sees the whole line.
        app = self.drive(calls)
        questions = app["questions"]
        self.assertEqual([question["kind"] for question in questions], ["grant", "send"])
        self.assertIn("reload", questions[1]["shown"])

    def test_a_no_is_final_for_the_run(self) -> None:
        app = self.drive(
            """
            call("first", lambda: enodix.session("r-pass"))
            call("again", lambda: enodix.session("r-pass"))
            call("listed", lambda: len(enodix.granted_sessions()))
            """,
            "--answer",
            "no",
        )
        result = app["result"]
        self.assertIn("you said no", result["first"]["refused"])
        self.assertIn("asks no more", result["again"]["refused"])
        self.assertEqual(result["listed"], 0)
        self.assertEqual(app["received"], "")


if __name__ == "__main__":
    unittest.main()
