"""Where the computer's policy forbids outdated algorithms, the bridge has
Paramiko, Netmiko and NAPALM leave them out (#496), from the app's own list."""

from __future__ import annotations

import os
import socket
import unittest
from typing import Any
from unittest import mock

import paramiko
from nornir import InitNornir
from nornir_netmiko.tasks import netmiko_send_command

import enodix
from enodix import enrich
from enodix.nornir import EnodixInventory

from support import DEVICE_HOSTNAME, BridgeTest

HOST = "devices/r-pass.yaml"


class Forbidden(BridgeTest):
    def setUp(self) -> None:
        super().setUp()
        self.trust_device()

    def policy(self, text: str) -> None:
        """A policy file standing for the computer's, for this test."""
        file = self.workspace.data / "policy.yaml"
        file.write_text(text, encoding="utf-8")
        patch = mock.patch.dict(os.environ, {"ENODIX_POLICY_FILE": str(file)})
        patch.start()
        self.addCleanup(patch.stop)

    def exported(self) -> Any:
        return enodix.inventory(str(self.workspace.root), hosts=[HOST])

    def test_without_such_a_policy_the_libraries_keep_their_defaults(self) -> None:
        self.assertIsNone(enodix.disabled_algorithms(self.exported()))
        # An older binary says nothing about it.
        self.assertIsNone(enodix.disabled_algorithms({"hosts": []}))
        host = EnodixInventory(str(self.workspace.root), hosts=[HOST]).load().hosts[HOST]
        self.assertNotIn("disabled_algorithms", host.connection_options["netmiko"].extras)
        self.assertNotIn("paramiko", host.connection_options)

    def test_paramiko_then_offers_nothing_outdated(self) -> None:
        self.policy("legacy_crypto: forbidden\n")
        exported = self.exported()
        disabled = enodix.disabled_algorithms(exported)
        assert disabled is not None
        self.assertEqual(sorted(disabled), ["ciphers", "kex", "keys", "macs"])
        ours, theirs = socket.socketpair()
        self.addCleanup(theirs.close)
        plain = paramiko.Transport(ours)
        self.addCleanup(plain.close)
        self.assertIn("aes128-cbc", plain.preferred_ciphers)
        self.assertIn("hmac-md5", plain.preferred_macs)
        ours, theirs = socket.socketpair()
        self.addCleanup(theirs.close)
        held = paramiko.Transport(ours, disabled_algorithms=disabled)
        self.addCleanup(held.close)
        offered = [
            *held.preferred_ciphers,
            *held.preferred_macs,
            *held.preferred_keys,
            *held.preferred_kex,
        ]
        for name in offered:
            self.assertNotRegex(name, "cbc|md5|sha1|^ssh-rsa|dss|arcfour")
        for some in (held.preferred_ciphers, held.preferred_macs, held.preferred_keys, held.preferred_kex):
            self.assertTrue(some)

    def test_nornir_hands_it_to_each_library_with_or_without_the_login(self) -> None:
        self.policy("legacy_crypto: forbidden\n")
        disabled = enodix.disabled_algorithms(self.exported())
        self.workspace.write(
            "devices/untrusted.yaml", "address: 127.0.0.1\nport: 1\nplatform: ios\n"
        )
        self.workspace.write("devices/t.yaml", "address: 127.0.0.1\nprotocol: telnet\n")
        with self.assertLogs("enodix", "WARNING"):
            hosts = (
                EnodixInventory(
                    str(self.workspace.root), hosts=[HOST, "devices/untrusted.yaml", "devices/t.yaml"]
                )
                .load()
                .hosts
            )

        def given(host: str, plugin: str) -> Any:
            extras = hosts[host].connection_options[plugin].extras
            return extras.get("optional_args", extras)["disabled_algorithms"]

        self.assertEqual(given(HOST, "netmiko"), disabled)
        self.assertEqual(given(HOST, "paramiko"), disabled)
        for plugin in ("netmiko", "paramiko", "napalm"):
            self.assertEqual(given("devices/untrusted.yaml", plugin), disabled)
            # That gives it no login.
            login = hosts["devices/untrusted.yaml"].get_connection_parameters(plugin)
            self.assertEqual((login.username, login.password), (None, None), plugin)
        self.assertIsNone(hosts[HOST].get_connection_parameters("paramiko").password)
        self.assertEqual(hosts[HOST]["enodix"]["login_plugins"], ["netmiko", "scrapli"])
        self.assertNotIn("paramiko", hosts["devices/t.yaml"].connection_options)

    def test_a_netmiko_task_still_reaches_a_modern_device(self) -> None:
        self.policy("legacy_crypto: forbidden\n")
        nr = InitNornir(
            inventory={
                "plugin": "EnodixInventory",
                "options": {"workspace": str(self.workspace.root), "hosts": [HOST]},
            },
            logging={"enabled": False},
        )
        self.addCleanup(nr.close_connections)
        result = nr.run(task=netmiko_send_command, command_string="show hostname")[HOST]
        self.assertFalse(result.failed, result[0].exception)
        self.assertIn(DEVICE_HOSTNAME, result[0].result)

    def test_filling_in_hands_it_to_the_drivers_that_take_it(self) -> None:
        self.policy("legacy_crypto: forbidden\n")
        exported = self.exported()
        disabled = enodix.disabled_algorithms(exported)
        [host] = exported["hosts"]
        for driver, takes in (("ios", True), ("eos", True), ("junos", False)):
            arguments = enrich.driver_arguments(host, {"username": "u"}, driver, disabled=disabled)
            self.assertEqual(
                arguments["optional_args"].get("disabled_algorithms"), disabled if takes else None, driver
            )


if __name__ == "__main__":
    unittest.main()
