"""Which connection plugins are given the login of an SSH host (#92): only
the ones that check its key against the app's keys, or the ones named on
purpose, with a warning each time."""

from __future__ import annotations

import logging
import unittest
from pathlib import Path
from typing import Any

import paramiko

import enodix
from enodix._tunnel import direct_host_keys
from enodix.nornir import EnodixInventory, build_inventory

from support import BridgeTest


def login_of(host: Any, plugin: str) -> Any:
    """The password a connection plugin would be given for a host."""
    return host.get_connection_parameters(plugin).password


class Plugins(BridgeTest):
    def load(self, hosts: Any = None, **options: Any) -> Any:
        return EnodixInventory(
            str(self.workspace.root), hosts=hosts or ["devices/r-pass.yaml"], **options
        ).load()

    def setUp(self) -> None:
        super().setUp()
        self.trust_device()

    def test_only_the_plugins_that_check_the_key_get_the_login(self) -> None:
        host = self.load().hosts["devices/r-pass.yaml"]
        # Not on the host, where nornir_paramiko (AutoAddPolicy) and every
        # other plugin would read it.
        self.assertIsNone(host.username)
        self.assertIsNone(host.password)
        self.assertEqual(sorted(host.connection_options), ["netmiko", "scrapli"])
        self.assertEqual(host["enodix"]["login_plugins"], ["netmiko", "scrapli"])
        self.assertEqual(host["enodix"]["unchecked_plugins"], [])
        for plugin in ("paramiko", "netconf", "napalm"):
            params = host.get_connection_parameters(plugin)
            self.assertEqual((params.username, params.password), (None, None), plugin)

    def test_napalm_gets_it_only_on_a_driver_that_goes_through_netmiko(self) -> None:
        for platform, checked in (
            ("ios", True),
            ("nxos_ssh", True),
            ("junos", False),
            ("iosxr_netconf", False),
            ("eos", False),
            ("nxos", False),
        ):
            with self.subTest(platform=platform):
                self.workspace.write(
                    "devices/n.yaml",
                    f"address: 127.0.0.1\nplatform: {platform}\ncredential_profile: lab\n",
                )
                host = self.load(["devices/n.yaml"]).hosts["devices/n.yaml"]
                self.assertEqual("napalm" in host.connection_options, checked)
                if checked:
                    args = host.get_connection_parameters("napalm").extras["optional_args"]
                    self.assertTrue(args["ssh_strict"])
                    self.assertFalse(args["system_host_keys"])

    def test_naming_a_plugin_gives_it_the_login_with_a_warning_for_that_plugin(self) -> None:
        with self.assertLogs("enodix", "WARNING") as logged:
            inventory = self.load(allow_unchecked_host_keys={"devices/r-pass.yaml": ["paramiko"]})
        host = inventory.hosts["devices/r-pass.yaml"]
        lab = self.server.profile("lab")
        self.assertEqual(login_of(host, "paramiko"), lab["auth"]["password"])
        self.assertEqual(host.get_connection_parameters("paramiko").username, lab["username"])
        self.assertEqual(host["enodix"]["unchecked_plugins"], ["paramiko"])
        # The others stay checked, and the plugins not named get nothing.
        self.assertEqual(host["enodix"]["login_plugins"], ["netmiko", "scrapli", "paramiko"])
        self.assertIsNone(login_of(host, "netconf"))
        [loud] = [line for line in logged.output if "man in the middle" in line]
        self.assertIn("devices/r-pass.yaml (paramiko)", loud)

    def test_a_checked_login_of_a_named_host_is_not_a_warning(self) -> None:
        with self.assertLogs("enodix", "WARNING") as logged:
            logging.getLogger("enodix").warning("marker")
            self.load(allow_unchecked_host_keys=["devices/r-pass.yaml"])
        self.assertFalse([line for line in logged.output if "man in the middle" in line])

    def test_napalm_junos_named_is_unchecked_and_warned(self) -> None:
        self.workspace.write(
            "devices/j.yaml", "address: 127.0.0.1\nplatform: junos\ncredential_profile: lab\n"
        )
        with self.assertLogs("enodix", "WARNING") as logged:
            inventory = self.load(["devices/j.yaml"], allow_unchecked_host_keys={"*": ["napalm"]})
        host = inventory.hosts["devices/j.yaml"]
        self.assertEqual(host["enodix"]["unchecked_plugins"], ["napalm"])
        self.assertEqual(login_of(host, "napalm"), self.server.profile("lab")["auth"]["password"])
        [loud] = [line for line in logged.output if "man in the middle" in line]
        self.assertIn("devices/j.yaml (napalm)", loud)

    def test_a_netmiko_login_on_a_napalm_driver_that_does_not_check_is_said_once(self) -> None:
        for name in ("devices/j.yaml", "devices/k.yaml"):
            self.workspace.write(
                name, "address: 127.0.0.1\nplatform: junos\ncredential_profile: lab\n"
            )
        with self.assertLogs("enodix", "WARNING") as logged:
            inventory = self.load(["devices/j.yaml", "devices/k.yaml", "devices/r-pass.yaml"])
        self.assertNotIn("napalm", inventory.hosts["devices/j.yaml"].connection_options)
        [warning] = [line for line in logged.output if "NAPALM driver" in line]
        self.assertIn("devices/j.yaml (junos)", warning)
        self.assertIn("devices/k.yaml (junos)", warning)
        self.assertNotIn("r-pass", warning)
        self.assertIn("['napalm']", warning)

    def test_a_mistyped_host_id_is_reported(self) -> None:
        with self.assertLogs("enodix", "WARNING") as logged:
            inventory = self.load(allow_unchecked_host_keys=["devices/r-pasz.yaml"])
        [warning] = [line for line in logged.output if "devices/r-pasz.yaml" in line]
        self.assertIn("not a host of this inventory", warning)
        self.assertEqual(inventory.hosts["devices/r-pass.yaml"]["enodix"]["unchecked_plugins"], [])

    def test_a_mapping_must_hold_lists_of_plugin_names(self) -> None:
        for value in (
            {"devices/r-pass.yaml": "paramiko"},
            {"devices/r-pass.yaml": [1]},
            {3: ["paramiko"]},
        ):
            with self.subTest(value=value), self.assertRaises(ValueError):
                EnodixInventory(str(self.workspace.root), allow_unchecked_host_keys=value)  # type: ignore[arg-type]

    def test_an_old_binary_that_reports_no_keys_is_said_so(self) -> None:
        root = self.workspace.root
        exported = enodix.inventory(root, hosts=["devices/r-pass.yaml"])
        for host in exported["hosts"]:
            del host["host_keys"]
        logins = {"devices/r-pass.yaml": enodix.credentials(root, "devices/r-pass.yaml")}
        with self.assertLogs("enodix", "WARNING"):
            inventory = build_inventory(exported, logins)
        reason = inventory.hosts["devices/r-pass.yaml"]["enodix"]["login_withheld"]
        self.assertIn("older than 0.7.0", reason)

    def test_a_host_trusted_through_a_certificate_authority_alone_is_said_so(self) -> None:
        (self.workspace.data / "known_hosts").write_text(
            f"@cert-authority [127.0.0.1]:{self.server.device_port} {self.server.device_key}\n",
            encoding="utf-8",
        )
        with self.assertLogs("enodix", "WARNING"):
            host = self.load().hosts["devices/r-pass.yaml"]
        self.assertIn("certificate authority", host["enodix"]["login_withheld"])


class DirectKnownHosts(unittest.TestCase):
    """The known-hosts file written for a host reached directly, read the
    way each library reads it."""

    KEY = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFZbPQb0yzjxYvpCjvyRGIJJq6rIXuDOvvxEcv5nkAPd"

    def entry(self, address: str, port: int) -> Any:
        return direct_host_keys(
            {"address": address, "settings": {"port": port}, "host_keys": [self.KEY]}
        )

    def test_a_mixed_case_address_is_found_as_written_and_in_lower_case(self) -> None:
        keys = paramiko.HostKeys(self.entry("Core-R1.Lab", 2222)["known_hosts"])
        for name in ("[Core-R1.Lab]:2222", "[core-r1.lab]:2222"):
            self.assertIsNotNone(keys.lookup(name), name)

    def test_the_bare_address_is_there_whatever_the_port_for_scrapli(self) -> None:
        for port in (22, 2222):
            with self.subTest(port=port):
                path = Path(self.entry("10.1.0.1", port)["known_hosts"])
                lines = path.read_text(encoding="utf-8").splitlines()
                self.assertIn(f"10.1.0.1 {self.KEY}", lines)
                self.assertEqual(f"[10.1.0.1]:{port} {self.KEY}" in lines, port != 22)

    def test_nothing_else_is_trusted(self) -> None:
        path = Path(self.entry("10.1.0.1", 22)["known_hosts"])
        self.assertEqual(path.read_text(encoding="utf-8"), f"10.1.0.1 {self.KEY}\n")


try:
    from scrapli.driver.generic import GenericDriver
    from scrapli.ssh_config import SSHKnownHosts
except ImportError:  # scrapli is optional
    GenericDriver = None  # type: ignore[assignment,misc]
    SSHKnownHosts = None  # type: ignore[assignment,misc]


@unittest.skipIf(GenericDriver is None, "scrapli is not installed")
class Scrapli(BridgeTest):
    def test_scrapli_finds_a_key_for_a_mixed_case_address_off_port_22(self) -> None:
        for address in ("Core-R1.Lab", "core-r1.lab"):
            known = SSHKnownHosts(
                direct_host_keys(
                    {
                        "address": "Core-R1.Lab",
                        "settings": {"port": 2222},
                        "host_keys": [self.server.device_key],
                    }
                )["known_hosts"]
            )
            self.assertIsNotNone(known.lookup(address), address)

    def test_scrapli_keeps_one_key_per_host_name_the_last_line_wins(self) -> None:
        rsa = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABAQC7vbqajDhA"
        path = direct_host_keys(
            {
                "address": "10.1.0.1",
                "settings": {"port": 22},
                "host_keys": [self.server.device_key, rsa],
            }
        )["known_hosts"]
        found = SSHKnownHosts(path).lookup("10.1.0.1")
        self.assertEqual(found["key_type"], "ssh-rsa")

    def connect(self) -> None:
        host = EnodixInventory(
            str(self.workspace.root), hosts=["devices/r-pass.yaml"]
        ).load().hosts["devices/r-pass.yaml"]
        params = host.get_connection_parameters("scrapli")
        extras = dict(params.extras)
        extras.pop("auth_secondary", None)  # the generic driver has no enable step
        conn = GenericDriver(
            host=host.hostname,
            port=host.port,
            auth_username=params.username,
            auth_password=params.password,
            transport="paramiko",
            timeout_socket=10,
            timeout_transport=10,
            timeout_ops=10,
            **extras,
        )
        conn.open()
        self.addCleanup(conn.close)

    def test_scrapli_opens_a_session_with_the_trusted_key_on_a_port_other_than_22(self) -> None:
        self.trust_device()
        self.connect()

    def test_scrapli_refuses_a_key_other_than_the_trusted_one(self) -> None:
        from support import JumpServer

        stranger = JumpServer()
        self.addCleanup(stranger.close)
        with open(self.workspace.data / "known_hosts", "a", encoding="utf-8") as known:
            known.write(f"[127.0.0.1]:{self.server.device_port} {stranger.key}\n")
        with self.assertRaises(Exception):
            self.connect()


if __name__ == "__main__":
    unittest.main()
