"""The headless binary's exit statuses as the bridge names them (#362):
``CliFailed.kind`` and the ``EXIT_*`` constants, through the built binary's
``backup`` against the device-mode test server."""

from __future__ import annotations

import unittest

import enodix
from enodix import _cli

from support import BridgeTest


class ExitStatus(BridgeTest):
    def backup(self, *options: str) -> object:
        return _cli.run(
            [
                "backup",
                str(self.workspace.root),
                "--host",
                "devices/r-pass.yaml",
                "--host",
                "devices/r-prod.yaml",
                "--json",
                *options,
            ]
        )

    def test_hosts_left_out_are_a_status_of_their_own(self) -> None:
        self.trust_device()
        # A production host: left out without --production, its login
        # never read.
        self.workspace.write(
            "devices/r-prod.yaml", "address: 127.0.0.1\nenvironment: production\n"
        )
        with self.assertRaises(enodix.CliFailed) as raised:
            self.backup()
        self.assertEqual(raised.exception.status, enodix.EXIT_SKIPPED, raised.exception.reason)
        self.assertEqual(raised.exception.kind, "skipped")
        self.assertIn("--allow-skipped", str(raised.exception))

        # Accepted: the summary, the production host among the skipped.
        summary = self.backup("--allow-skipped")
        assert isinstance(summary, dict)
        self.assertTrue(summary["ok"], summary)
        self.assertEqual([host["id"] for host in summary["hosts"]], ["devices/r-pass.yaml"])
        self.assertEqual(
            [(host["id"], host["reason"]["kind"]) for host in summary["skipped"]],
            [("devices/r-prod.yaml", "production")],
        )

    def test_a_command_line_it_does_not_understand_and_a_refusal(self) -> None:
        with self.assertRaises(enodix.CliFailed) as raised:
            self.backup("--allow-skipped=yes")
        self.assertEqual(raised.exception.status, enodix.EXIT_USAGE)
        self.assertEqual(raised.exception.kind, "usage")

        with self.assertRaises(enodix.CliFailed) as raised:
            _cli.run(["backup", str(self.workspace.root / "nowhere"), "--json"])
        self.assertEqual(raised.exception.status, enodix.EXIT_FAILED)
        self.assertEqual(raised.exception.kind, "failed")

    def test_every_status_has_a_name(self) -> None:
        kinds = {
            status: enodix.CliFailed("", status, "").kind
            for status in (
                enodix.EXIT_FAILED,
                enodix.EXIT_USAGE,
                enodix.EXIT_SKIPPED,
                enodix.EXIT_NOT_KEPT,
                enodix.EXIT_NOT_RUN,
                enodix.EXIT_TIMED_OUT,
                101,
            )
        }
        self.assertEqual(
            kinds,
            {
                1: "failed",
                2: "usage",
                3: "skipped",
                4: "not_kept",
                5: "not_run",
                6: "timed_out",
                101: "unknown",
            },
        )
        self.assertEqual(enodix.EXIT_OK, 0)


if __name__ == "__main__":
    unittest.main()
