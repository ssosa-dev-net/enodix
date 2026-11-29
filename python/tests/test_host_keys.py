"""The login only goes to an SSH host whose key the app trusts (#92): a
host with no trusted key gets none unless it is named on purpose, and a
key other than the trusted one is refused by the library."""

from __future__ import annotations

import unittest
from typing import Any, List

from nornir import InitNornir
from nornir_netmiko.tasks import netmiko_send_command

from enodix.nornir import EnodixInventory

from support import BridgeTest, JumpServer

#: The libraries whose connection options the plugin fills in.
LIBRARIES = ("netmiko", "scrapli", "napalm")
DEVICES = ["devices/r-pass.yaml", "devices/r-key.yaml", "devices/r-agent.yaml"]


class UncheckedHosts(BridgeTest):
    def load(self, hosts: Any = None, **options: Any) -> Any:
        return EnodixInventory(str(self.workspace.root), hosts=hosts or DEVICES, **options).load()

    def assert_no_login(self, host: Any) -> None:
        self.assertIsNone(host.username, host.name)
        self.assertIsNone(host.password, host.name)
        self.assertEqual(host.connection_options, {}, host.name)
        for library in LIBRARIES:
            self.assertEqual(host.get_connection_parameters(library).extras, {}, (host.name, library))
        self.assertFalse(host["enodix"]["host_key_checked"])
        self.assertIn("trust and remember its key", host["enodix"]["login_withheld"])

    def test_no_trusted_key_no_login_of_any_kind(self) -> None:
        secrets: List[str] = [
            self.server.profile("lab")["auth"]["password"],
            self.server.profile("lab")["enable_secret"],
            self.server.profile("keys")["auth"]["passphrase"],
        ]
        with self.assertLogs("enodix", "WARNING") as logged:
            inventory = self.load()
        for name in DEVICES:
            host = inventory.hosts[name]
            self.assert_no_login(host)
            text = repr(host.data) + repr(host.connection_options)
            for secret in secrets:
                self.assertNotIn(secret, text)
        [warning] = [line for line in logged.output if "NO login" in line]
        for name in DEVICES:
            self.assertIn(name, warning)
        self.assertIn("connect to each once in the app", warning)

    def test_a_host_with_a_trusted_key_keeps_its_login_and_is_not_named(self) -> None:
        self.trust_device()
        self.workspace.write("devices/new.yaml", "address: 192.0.2.44\n")
        with self.assertLogs("enodix", "WARNING") as logged:
            inventory = self.load(["devices/r-pass.yaml", "devices/new.yaml"])
        trusted = inventory.hosts["devices/r-pass.yaml"]
        self.assertEqual(
            trusted.get_connection_parameters("netmiko").username, self.server.profile("lab")["username"]
        )
        self.assertIsNone(trusted["enodix"]["login_withheld"])
        self.assert_no_login(inventory.hosts["devices/new.yaml"])
        [warning] = [line for line in logged.output if "NO login" in line]
        self.assertNotIn("r-pass", warning)

    def test_naming_a_host_sends_its_login_with_a_loud_warning_for_that_host_only(self) -> None:
        with self.assertLogs("enodix", "WARNING") as logged:
            inventory = self.load(allow_unchecked_host_keys=["devices/r-pass.yaml"])
        named = inventory.hosts["devices/r-pass.yaml"]
        self.assertEqual(
            named.get_connection_parameters("netmiko").password, self.server.profile("lab")["auth"]["password"]
        )
        self.assertIsNone(named["enodix"]["login_withheld"])
        self.assertFalse(named["enodix"]["host_key_checked"])
        self.assert_no_login(inventory.hosts["devices/r-key.yaml"])
        self.assert_no_login(inventory.hosts["devices/r-agent.yaml"])
        [loud] = [line for line in logged.output if "man in the middle" in line]
        self.assertIn("devices/r-pass.yaml", loud)
        self.assertNotIn("r-key", loud)
        [quiet] = [line for line in logged.output if "NO login" in line]
        self.assertNotIn("r-pass", quiet)

    def test_true_names_every_host(self) -> None:
        with self.assertLogs("enodix", "WARNING") as logged:
            inventory = self.load(allow_unchecked_host_keys=True)
        for name in DEVICES:
            self.assertEqual(
                inventory.hosts[name].get_connection_parameters("netmiko").username,
                self.server.profile("lab")["username"],
            )
        [loud] = [line for line in logged.output if "man in the middle" in line]
        for name in DEVICES:
            self.assertIn(name, loud)

    def test_an_option_that_is_not_false_true_or_ids_is_refused(self) -> None:
        # A string would be taken as a list of letters; a typo must not
        # turn the check off.
        for value in ("devices/r-pass.yaml", 1, [3]):
            with self.subTest(value=value), self.assertRaises(ValueError):
                EnodixInventory(str(self.workspace.root), allow_unchecked_host_keys=value)  # type: ignore[arg-type]
        for value in (False, None, [], ()):
            EnodixInventory(str(self.workspace.root), allow_unchecked_host_keys=value)  # type: ignore[arg-type]

    def test_a_host_behind_a_jump_host_that_is_not_tunnelled_gets_no_login(self) -> None:
        self.workspace.write(
            "behind/r1.yaml",
            f"address: 127.0.0.1\nport: {self.server.device_port}\ncredential_profile: lab\n"
            "jump_host: devices/r-pass.yaml\n",
        )
        with self.assertLogs("enodix", "WARNING") as logged:
            inventory = self.load(["behind/r1.yaml"], tunnels=False)
        host = inventory.hosts["behind/r1.yaml"]
        self.assertIn("tunnels off", host["enodix"]["tunnel_error"])
        self.assertIsNone(host.password)
        self.assertEqual(host.get_connection_parameters("netmiko").extras, {})
        self.assertIn("NO login", " ".join(logged.output))
        with self.assertLogs("enodix", "WARNING") as loud_logged:
            named = self.load(["behind/r1.yaml"], tunnels=False, allow_unchecked_host_keys=["behind/r1.yaml"])
        self.assertEqual(
            named.hosts["behind/r1.yaml"].get_connection_parameters("netmiko").password,
            self.server.profile("lab")["auth"]["password"],
        )
        # Every use of the opt-out warns, a host that was not tunnelled too.
        [loud] = [line for line in loud_logged.output if "man in the middle" in line]
        self.assertIn("behind/r1.yaml", loud)

    def test_a_telnet_host_has_no_host_key_and_is_left_as_it_was(self) -> None:
        self.workspace.write("devices/t.yaml", "address: 192.0.2.7\nprotocol: telnet\ncredential_profile: lab\n")
        inventory = self.load(["devices/t.yaml"])
        host = inventory.hosts["devices/t.yaml"]
        self.assertEqual(host.username, self.server.profile("lab")["username"])
        self.assertIsNone(host["enodix"]["login_withheld"])

    def test_without_credentials_there_is_nothing_to_withhold(self) -> None:
        inventory = self.load(credentials=False)
        for name in DEVICES:
            self.assertIsNone(inventory.hosts[name]["enodix"]["login_withheld"])

    def test_a_task_on_an_unchecked_host_has_no_password_to_send(self) -> None:
        nr = InitNornir(
            runner={"plugin": "threaded", "options": {"num_workers": 1}},
            inventory={
                "plugin": "EnodixInventory",
                "options": {"workspace": str(self.workspace.root), "hosts": ["devices/r-pass.yaml"]},
            },
            logging={"enabled": False},
        )
        self.addCleanup(nr.close_connections)
        host = nr.inventory.hosts["devices/r-pass.yaml"]
        self.assertIsNone(host.password)
        result = nr.run(task=netmiko_send_command, command_string="show hostname")["devices/r-pass.yaml"]
        self.assertTrue(result.failed)


class KeyChecks(BridgeTest):
    def run_task(self) -> Any:
        nr = InitNornir(
            runner={"plugin": "threaded", "options": {"num_workers": 1}},
            inventory={
                "plugin": "EnodixInventory",
                "options": {"workspace": str(self.workspace.root), "hosts": ["devices/r-pass.yaml"]},
            },
            logging={"enabled": False},
        )
        self.addCleanup(nr.close_connections)
        host = nr.inventory.hosts["devices/r-pass.yaml"]
        return host, nr.run(task=netmiko_send_command, command_string="show hostname")["devices/r-pass.yaml"]

    def test_a_key_other_than_the_trusted_one_is_refused(self) -> None:
        stranger = JumpServer()
        self.addCleanup(stranger.close)
        with open(self.workspace.data / "known_hosts", "a", encoding="utf-8") as known:
            known.write(f"[127.0.0.1]:{self.server.device_port} {stranger.key}\n")
        host, result = self.run_task()
        self.assertTrue(host["enodix"]["host_key_checked"])
        self.assertTrue(host.get_connection_parameters("netmiko").extras["ssh_strict"])
        self.assertTrue(result.failed)
        self.assertIn("does not match", str(result[0].exception))

    def test_the_trusted_key_is_accepted(self) -> None:
        self.trust_device()
        _, result = self.run_task()
        self.assertFalse(result.failed, result[0].exception)


if __name__ == "__main__":
    unittest.main()
