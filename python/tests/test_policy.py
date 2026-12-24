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
from nornir.core.inventory import ConnectionOptions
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
        self.assertEqual(host.defaults.connection_options, {})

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

    def load(self, *hosts: str, **options: Any) -> Any:
        return EnodixInventory(str(self.workspace.root), hosts=list(hosts), **options).load()

    def test_nornir_hands_it_to_each_library_and_no_login_with_it(self) -> None:
        self.policy("legacy_crypto: forbidden\n")
        disabled = enodix.disabled_algorithms(self.exported())
        untrusted = "devices/untrusted.yaml"
        self.workspace.write(untrusted, "address: 127.0.0.1\nport: 1\nplatform: ios\n")
        self.workspace.write("devices/i.yaml", "address: 127.0.0.1\nplatform: ios\n")
        with self.assertLogs("enodix", "WARNING"):
            hosts = self.load(HOST, untrusted, "devices/i.yaml").hosts

        def given(host: str, plugin: str) -> Any:
            extras = hosts[host].get_connection_parameters(plugin).extras
            return extras.get("optional_args", extras).get("disabled_algorithms")

        for host in (HOST, untrusted):
            for plugin in ("netmiko", "paramiko"):
                self.assertEqual(given(host, plugin), disabled, (host, plugin))
        self.assertEqual(given("devices/i.yaml", "napalm"), disabled)
        for plugin in ("netmiko", "paramiko", "napalm"):
            login = hosts[untrusted].get_connection_parameters(plugin)
            self.assertEqual((login.username, login.password), (None, None), plugin)
        self.assertIsNone(hosts[HOST].get_connection_parameters("paramiko").password)
        self.assertEqual(hosts[HOST]["enodix"]["login_plugins"], ["netmiko", "scrapli"])
        self.assertEqual(sorted(hosts[HOST].connection_options), ["netmiko", "scrapli"])
        self.assertEqual(hosts[untrusted].connection_options, {})

    def test_the_options_of_a_script_are_not_hidden(self) -> None:
        """A host's extras would replace a group's or the defaults': a
        script's own host key check would be gone."""
        self.policy("legacy_crypto: forbidden\n")
        untrusted = "devices/untrusted.yaml"
        self.workspace.write(untrusted, "address: 127.0.0.1\nport: 1\nplatform: ios\n")
        own = {"ssh_strict": True, "system_host_keys": True}
        for where in ("group", "defaults"):
            with self.subTest(where=where):
                with self.assertLogs("enodix", "WARNING"):
                    inventory = self.load(untrusted)
                level = inventory.defaults if where == "defaults" else inventory.groups["devices"]
                for plugin in ("netmiko", "paramiko", "napalm"):
                    level.connection_options[plugin] = ConnectionOptions(extras=dict(own))
                    host = inventory.hosts[untrusted]
                    self.assertEqual(host.get_connection_parameters(plugin).extras, own, plugin)

    def test_napalm_iosxr_gets_it_and_junos_does_not(self) -> None:
        self.policy("legacy_crypto: forbidden\n")
        disabled = enodix.disabled_algorithms(self.exported())
        for platform, takes in (("iosxr", True), ("junos", False)):
            self.workspace.write("devices/n.yaml", f"address: 127.0.0.1\nplatform: {platform}\n")
            with self.assertLogs("enodix", "WARNING"):
                inventory = self.load(
                    "devices/n.yaml", allow_unchecked_host_keys={"devices/n.yaml": ["napalm"]}
                )
            extras = inventory.hosts["devices/n.yaml"].get_connection_parameters("napalm").extras
            self.assertEqual(
                extras["optional_args"].get("disabled_algorithms"), disabled if takes else None, platform
            )

    def test_a_fortigate_keeps_the_key_exchanges_netmiko_picks_for_it(self) -> None:
        self.policy("legacy_crypto: forbidden\n")
        self.workspace.write("devices/f.yaml", "address: 127.0.0.1\nplatform: fortinet\n")
        extras = self.load("devices/f.yaml").hosts["devices/f.yaml"].connection_options["netmiko"].extras
        ours, theirs = socket.socketpair()
        self.addCleanup(theirs.close)
        transport = paramiko.Transport(ours, disabled_algorithms=extras["disabled_algorithms"])
        self.addCleanup(transport.close)
        self.assertEqual(list(transport.preferred_kex), ["diffie-hellman-group-exchange-sha256"])
        self.assertNotIn("aes128-cbc", transport.preferred_ciphers)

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
        for driver, takes in (("ios", True), ("eos", True), ("iosxr", True), ("junos", False)):
            arguments = enrich.driver_arguments(host, {"username": "u"}, driver, disabled=disabled)
            self.assertEqual(
                arguments["optional_args"].get("disabled_algorithms"), disabled if takes else None, driver
            )


if __name__ == "__main__":
    unittest.main()
