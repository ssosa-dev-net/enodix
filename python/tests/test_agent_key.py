"""The agent key an agent profile names (#262): Netmiko (through the Nornir
inventory) and NAPALM's arguments (host enrichment) offer that key alone
with "only this key", or first without it, and a host whose only allowed
key the agent does not hold gets no login.

The test server's SSH agent (``--named-key-agent``) holds a decoy key and
the device's (listed in no fixed order); ``SSH_AUTH_SOCK`` points at it
for each test, so the user's own agent is never asked. The device writes
the fingerprints of the keys clients tried (``--keys-tried``)."""

from __future__ import annotations

import os
import time
import unittest
from typing import List
from unittest import mock

from nornir import InitNornir
from nornir_netmiko.tasks import netmiko_send_command

from enodix import enrich
from enodix._agent_key import SSH_AUTH_SOCK, AgentKeyRefused, AgentKeys, choose, fingerprint, login_options

from support import DEVICE_HOSTNAME, BridgeTest


class AgentKeyLogins(BridgeTest):
    NAMED_KEY_AGENT = True

    def setUp(self) -> None:
        super().setUp()
        assert self.server.ssh_agent is not None
        environment = mock.patch.dict(os.environ, {SSH_AUTH_SOCK: self.server.ssh_agent})
        environment.start()
        self.addCleanup(environment.stop)
        self.device_key = self.server.profile("agent-only")["auth"]["key"]
        self.decoy_key = self.server.profile("agent-decoy")["auth"]["key"]

    def host_with(self, profile: str) -> str:
        name = f"devices/r-{profile}.yaml"
        self.workspace.write(name, f"address: 127.0.0.1\ncredential_profile: {profile}\n")
        return name

    def run_task(self, host: str):  # type: ignore[no-untyped-def]
        self.trust_device()
        nr = InitNornir(
            runner={"plugin": "threaded", "options": {"num_workers": 1}},
            inventory={
                "plugin": "EnodixInventory",
                "options": {"workspace": str(self.workspace.root), "hosts": [host]},
            },
            logging={"enabled": False},
        )
        self.addCleanup(nr.close_connections)
        return nr, nr.run(task=netmiko_send_command, command_string="show hostname")[host]

    def keys_tried(self, at_least: int) -> List[str]:
        """The keys the device saw tried, once it has written ``at_least``
        of them (and a moment more, for any that would follow)."""
        deadline = time.monotonic() + 10
        while len(self.server.keys_tried()) < at_least and time.monotonic() < deadline:
            time.sleep(0.02)
        time.sleep(0.3)
        return self.server.keys_tried()

    def test_the_agent_holds_the_decoy_and_the_device_key(self) -> None:
        # What the tests below rely on. The test agent lists its keys in no
        # fixed order, so the test that names the decoy is the one that
        # shows the device key is never offered.
        listed = sorted(fingerprint(blob) for blob, _ in AgentKeys().listed())
        self.assertEqual(listed, sorted([self.decoy_key, self.device_key]))

    def test_only_this_key_offers_that_key_alone(self) -> None:
        host = self.host_with("agent-only")
        _, result = self.run_task(host)
        self.assertFalse(result.failed, result[0].exception)
        self.assertIn(DEVICE_HOSTNAME, result[0].result)
        self.assertEqual(self.keys_tried(1), [self.device_key])

    def test_only_a_refused_key_is_offered_and_no_other(self) -> None:
        # The lockout case: the named key is refused, and the device's own
        # key, which the agent also holds, is never offered.
        host = self.host_with("agent-decoy")
        _, result = self.run_task(host)
        self.assertTrue(result.failed)
        self.assertEqual(self.keys_tried(1), [self.decoy_key])

    def test_the_named_key_goes_first_without_only(self) -> None:
        host = self.host_with("agent-first")
        nr, result = self.run_task(host)
        self.assertFalse(result.failed, result[0].exception)
        self.assertEqual(self.keys_tried(1), [self.device_key])
        extras = nr.inventory.hosts[host].get_connection_parameters("netmiko").extras
        self.assertTrue(extras["allow_agent"])

    def test_options_of_each_library(self) -> None:
        self.trust_device()
        only = self.host_with("agent-only")
        from enodix.nornir import EnodixInventory

        inventory = EnodixInventory(str(self.workspace.root), hosts=[only]).load()
        host = inventory.hosts[only]
        netmiko = host.get_connection_parameters("netmiko").extras
        self.assertEqual(fingerprint(netmiko["pkey"].blob), self.device_key)
        self.assertFalse(netmiko["allow_agent"])
        self.assertFalse(netmiko["use_keys"])
        scrapli = host.get_connection_parameters("scrapli").extras
        self.assertEqual(scrapli["transport_options"], {"open_cmd": ["-o", "IdentitiesOnly=yes"]})
        with open(scrapli["auth_private_key"], encoding="ascii") as public:
            kind, encoded = public.read().split()
        self.assertEqual(kind, "ssh-ed25519")
        import base64

        self.assertEqual(fingerprint(base64.b64decode(encoded)), self.device_key)
        self.assertIsNone(host["enodix"]["login_withheld"])

    def test_a_key_the_agent_does_not_hold_gives_no_login(self) -> None:
        self.trust_device()
        host = self.host_with("agent-only")
        nowhere = (
            r"\\.\pipe\enodix-test-no-agent-here"
            if os.name == "nt"
            else str(self.workspace.data / "no-agent.sock")
        )
        from enodix.nornir import EnodixInventory

        with mock.patch.dict(os.environ, {SSH_AUTH_SOCK: nowhere}):
            with self.assertLogs("enodix", "WARNING") as logged:
                inventory = EnodixInventory(str(self.workspace.root), hosts=[host]).load()
        data = inventory.hosts[host]["enodix"]
        self.assertEqual(data["login_plugins"], [])
        self.assertIn("holds no key named", data["login_withheld"])
        self.assertIn(host, "\n".join(logged.output))
        self.assertEqual(self.server.keys_tried(), [])

    def test_only_the_plugins_held_to_one_key_get_a_login(self) -> None:
        # NAPALM on a driver that does not go through Netmiko (here junos,
        # PyEZ) reads no pkey and would offer every key: even allowed by
        # the user, it gets no login; Netmiko and scrapli still do.
        self.trust_device()
        name = "devices/r-junos.yaml"
        self.workspace.write(name, "address: 127.0.0.1\nplatform: junos\ncredential_profile: agent-only\n")
        from enodix.nornir import EnodixInventory

        with self.assertLogs("enodix", "WARNING") as logged:
            inventory = EnodixInventory(
                str(self.workspace.root), hosts=[name], allow_unchecked_host_keys={name: ["napalm"]}
            ).load()
        data = inventory.hosts[name]["enodix"]
        self.assertNotIn("napalm", data["login_plugins"])
        self.assertIn("netmiko", data["login_plugins"])
        self.assertIn("scrapli", data["login_plugins"])
        self.assertNotIn("napalm", inventory.hosts[name].connection_options)
        self.assertTrue(any("napalm" in line and name in line for line in logged.output), logged.output)

    def test_a_telnet_host_keeps_its_username_whatever_the_agent_holds(self) -> None:
        # No key is used over telnet: "only this key" refuses nothing there.
        name = "devices/t-agent.yaml"
        self.workspace.write(name, "address: 192.0.2.7\nprotocol: telnet\ncredential_profile: agent-only\n")
        nowhere = (
            r"\\.\pipe\enodix-test-no-agent-here"
            if os.name == "nt"
            else str(self.workspace.data / "no-agent.sock")
        )
        from enodix.nornir import EnodixInventory

        with mock.patch.dict(os.environ, {SSH_AUTH_SOCK: nowhere}):
            inventory = EnodixInventory(str(self.workspace.root), hosts=[name]).load()
        host = inventory.hosts[name]
        self.assertEqual(host.username, self.server.profile("agent-only")["username"])
        self.assertIsNone(host["enodix"]["login_withheld"])

    def test_enrichment_gives_napalm_the_named_key_alone(self) -> None:
        host = {"address": "127.0.0.1", "settings": {"port": self.server.device_port}}
        login = {"username": "u", "auth": dict(self.server.profile("agent-only")["auth"]), "enable_secret": None}
        optional = enrich.driver_arguments(host, login, "ios")["optional_args"]
        self.assertEqual(fingerprint(optional["pkey"].blob), self.device_key)
        self.assertFalse(optional["allow_agent"])
        self.assertFalse(optional["use_keys"])
        first = {"username": "u", "auth": dict(self.server.profile("agent-first")["auth"]), "enable_secret": None}
        optional = enrich.driver_arguments(host, first, "ios")["optional_args"]
        self.assertEqual(fingerprint(optional["pkey"].blob), self.device_key)
        self.assertTrue(optional["allow_agent"])


class Choosing(unittest.TestCase):
    """How a name picks a key, as the app picks it (no agent needed)."""

    KEYS = [
        (b"\x00\x00\x00\x0bssh-ed25519" + b"\x01" * 36, "laptop"),
        (b"\x00\x00\x00\x0bssh-ed25519" + b"\x02" * 36, "work"),
        (b"\x00\x00\x00\x0bssh-ed25519" + b"\x03" * 36, "work"),
    ]

    def test_by_fingerprint_with_or_without_its_prefix(self) -> None:
        wanted = fingerprint(self.KEYS[1][0])
        self.assertEqual(choose(wanted, self.KEYS), self.KEYS[1])
        self.assertEqual(choose(wanted.removeprefix("SHA256:"), self.KEYS), self.KEYS[1])

    def test_by_comment_the_first_that_has_it(self) -> None:
        self.assertEqual(choose("work", self.KEYS), self.KEYS[1])
        self.assertIsNone(choose("", self.KEYS))
        self.assertIsNone(choose("nobody", self.KEYS))

    def test_without_a_named_key_the_whole_agent_is_used(self) -> None:
        self.assertEqual(
            login_options({"kind": "agent"})["paramiko"], {"allow_agent": True}
        )

    def test_enrichment_refuses_only_this_key_on_drivers_that_ignore_it(self) -> None:
        host = {"address": "10.0.0.1", "settings": {"port": 22}}
        only = {"username": "u", "auth": {"kind": "agent", "key": "SHA256:x", "only_this_key": True}}
        for driver in ("junos", "iosxr", "iosxr_netconf", "nxos"):
            with self.subTest(driver=driver):
                with self.assertRaises(AgentKeyRefused) as refused:
                    enrich.driver_arguments(host, only, driver)
                self.assertIn(driver, str(refused.exception))
        # Without "only" they keep the whole agent.
        first = {"username": "u", "auth": {"kind": "agent", "key": "SHA256:x"}}
        keys = AgentKeys()
        keys._keys = []
        optional = enrich.driver_arguments(host, first, "junos", agent_keys=keys)["optional_args"]
        self.assertTrue(optional["allow_agent"])

    def test_only_a_key_not_held_is_refused_and_otherwise_the_whole_agent(self) -> None:
        keys = AgentKeys()
        keys._keys = list(self.KEYS)
        with self.assertRaises(AgentKeyRefused):
            login_options({"kind": "agent", "key": "nobody", "only_this_key": True}, keys)
        self.assertEqual(
            login_options({"kind": "agent", "key": "nobody"}, keys)["paramiko"],
            {"allow_agent": True},
        )


if __name__ == "__main__":
    unittest.main()
