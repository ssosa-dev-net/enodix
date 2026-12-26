"""Devices whose outdated algorithms the Python libraries no longer have
(#667): enodix logs in to them and carries the session. The real libraries
reach a test device that offers nothing newer than SHA-1 and CBC, which they
cannot reach by themselves; directly, and behind a jump host."""

from __future__ import annotations

import logging
import tempfile
from pathlib import Path
from typing import Any, Dict
from unittest import mock

import paramiko
from netmiko import ConnectHandler
from nornir import InitNornir
from nornir.core import Nornir
from nornir_napalm.plugins.tasks import napalm_cli
from nornir_netmiko.tasks import netmiko_send_command
from nornir_scrapli.tasks import send_command

import enodix
from enodix import enrich
from enodix._tunnel import _close_all as close_all_tunnels

from support import DEVICE_HOSTNAME, BridgeTest, JumpServer
from test_tunnels import Records

HOSTS = ["old/r1.yaml", "old/behind.yaml"]


class LegacyLoginTest(BridgeTest):
    OLD_ROUTER = True

    def setUp(self) -> None:
        super().setUp()
        self.bastion = JumpServer()
        self.addCleanup(self.bastion.close)
        self.port = self.server.old_router_port
        lab = "credential_profile: lab\n"
        self.workspace.write("bastion.yaml", f"address: 127.0.0.1\nport: {self.bastion.port}\n{lab}")
        self.workspace.write(
            "old/_folder.yaml",
            f"port: {self.port}\nplatform: cisco_ios\nlegacy_crypto: true\n{lab}",
        )
        self.workspace.write("old/r1.yaml", "address: 127.0.0.1\n")
        self.workspace.write("old/behind.yaml", "address: 127.0.0.1\njump_host: bastion.yaml\n")
        with open(self.workspace.data / "known_hosts", "a", encoding="utf-8") as known:
            known.write(f"[127.0.0.1]:{self.port} {self.server.old_router_key}\n")
            known.write(f"[127.0.0.1]:{self.bastion.port} {self.bastion.key}\n")
        self.addCleanup(close_all_tunnels)
        self.records = Records()
        logger = logging.getLogger("enodix")
        logger.addHandler(self.records)
        self.addCleanup(logger.removeHandler, self.records)

    def nornir(self, **options: Any) -> Nornir:
        nr = InitNornir(
            runner={"plugin": "serial"},
            inventory={
                "plugin": "EnodixInventory",
                "options": {"workspace": str(self.workspace.root), "folder": "old", **options},
            },
            logging={"enabled": False},
        )
        self.addCleanup(nr.close_connections)
        return nr

    def test_a_connection_the_device_ends_fails_the_script(self) -> None:
        nr = self.nornir(hosts=["old/r1.yaml"], folder=None)
        host = nr.inventory.hosts["old/r1.yaml"]
        connection = host.get_connection("netmiko", nr.config)
        self.assertIn(DEVICE_HOSTNAME, connection.find_prompt())
        self.server.close()
        with self.assertRaises(Exception):
            connection.send_command("show version")

    def test_the_library_alone_cannot_reach_it(self) -> None:
        transport = paramiko.Transport(("127.0.0.1", self.port))
        self.addCleanup(transport.close)
        with self.assertRaises(paramiko.SSHException):
            transport.start_client(timeout=20)

    def test_nornir_tasks_reach_it_with_netmiko(self) -> None:
        nr = self.nornir()
        self.assertEqual(sorted(nr.inventory.hosts), sorted(HOSTS))
        for host in nr.inventory.hosts.values():
            data = host["enodix"]
            self.assertTrue(data["legacy_login"])
            self.assertTrue(data["host_key_checked"])
            self.assertIsNone(data["legacy_login_error"])
            self.assertEqual(data["login"], "password")
            self.assertEqual(data["login_plugins"], ["netmiko", "scrapli"])
        done = nr.run(netmiko_send_command, command_string="show version")
        self.assertFalse(done.failed, [str(one.exception) for one in done.values()])
        for host, result in done.items():
            self.assertIn(DEVICE_HOSTNAME, nr.inventory.hosts[host].get_connection("netmiko", nr.config).find_prompt())
            self.assertTrue(result.result)
        self.records.wait_for("outdated algorithms")

    def test_scrapli_reaches_it(self) -> None:
        nr = self.nornir()
        config = self.workspace.data / "ssh_config"
        config.write_text("", encoding="utf-8")
        for host in nr.inventory.hosts.values():
            # The transport that is pip-installed with the tests.
            options = host.connection_options["scrapli"]
            options.platform = "cisco_iosxe"
            options.extras["transport"] = "paramiko"
            # Not the computer's own SSH config.
            options.extras["ssh_config_file"] = str(config)
        done = nr.run(send_command, command="show hostname")
        self.assertFalse(done.failed, [str(one.exception) for one in done.values()])

    def test_a_host_reached_directly_keeps_its_address_for_everything_else(self) -> None:
        nr = self.nornir(tunnel_ports=[self.port])
        login = self.server.profile("lab")
        host = nr.inventory.hosts["old/r1.yaml"]
        self.assertEqual((host.hostname, host.port), ("127.0.0.1", self.port))
        self.assertIsNone(host["enodix"]["tunnel"])
        own = {"address": "127.0.0.1", "port": self.port}
        self.assertEqual(host["enodix"]["ports"], {self.port: own})
        self.assertIsNone(host.password)
        netmiko = host.get_connection_parameters("netmiko")
        self.assertNotEqual(netmiko.port, self.port)
        self.assertNotEqual(netmiko.password, login["auth"]["password"])
        self.assertEqual(netmiko.extras["secret"], login["enable_secret"])
        # A plugin of neither kind is given no login, as before.
        paramiko_options = host.get_connection_parameters("paramiko")
        self.assertEqual((paramiko_options.port, paramiko_options.password), (self.port, None))
        # Nor does the data that scripts print hold one.
        for each in nr.inventory.hosts.values():
            password = each.get_connection_parameters("netmiko").password
            self.assertNotIn(password, repr(each.data))

    def test_a_plugin_that_does_not_check_goes_to_the_device_itself(self) -> None:
        nr = self.nornir(allow_unchecked_host_keys={"old/r1.yaml": ["paramiko"]})
        given = nr.inventory.hosts["old/r1.yaml"].get_connection_parameters("paramiko")
        login = self.server.profile("lab")
        self.assertEqual((given.port, given.password), (self.port, login["auth"]["password"]))

    def test_turned_off_the_hosts_are_as_before(self) -> None:
        nr = self.nornir(legacy_login=False)
        direct = nr.inventory.hosts["old/r1.yaml"]
        self.assertFalse(direct["enodix"]["legacy_login"])
        given = direct.get_connection_parameters("netmiko")
        self.assertEqual(given.port, self.port)
        self.assertEqual(given.password, self.server.profile("lab")["auth"]["password"])

    def test_an_older_binary_is_not_given_the_option(self) -> None:
        exported = enodix.inventory(self.workspace.root, folder="old")
        for host in exported["hosts"]:
            del host["legacy_login"]
        with mock.patch("enodix.nornir.inventory", return_value=exported):
            nr = self.nornir()
        for host in nr.inventory.hosts.values():
            self.assertFalse(host["enodix"]["legacy_login"])
        self.assertTrue(nr.inventory.hosts["old/behind.yaml"]["enodix"]["tunnel"])

    def test_a_device_without_a_trusted_key_is_not_logged_in_to(self) -> None:
        (self.workspace.data / "known_hosts").write_text("", encoding="utf-8")
        nr = self.nornir(hosts=["old/r1.yaml"], folder=None)
        data = nr.inventory.hosts["old/r1.yaml"]["enodix"]
        self.assertFalse(data["legacy_login"])
        self.assertIn("has not trusted its host key", data["legacy_login_error"])
        self.assertTrue(data["login_withheld"])
        self.records.wait_for("not logged in to by enodix")

    def test_tunnels_give_the_login_apart(self) -> None:
        with enodix.tunnels(self.workspace.root, folder="old", ports=[self.bastion.port], legacy_login=True) as open_:
            self.assertEqual(sorted(open_.hosts), sorted(HOSTS))
            exported = enodix.inventory(self.workspace.root, folder="old")
            hosts = {host["id"]: host for host in exported["hosts"]}
            for name in HOSTS:
                entry, login = open_.hosts[name], open_.login(name)
                assert login is not None
                self.assertTrue(entry["legacy_login"])
                self.assertNotIn(login["password"], repr(open_.hosts))
                self.assertEqual(open_.endpoint(hosts[name], self.port), (entry["address"], entry["port"]))
                options: Dict[str, Any] = enodix.host_key_options(entry)["netmiko"]
                connection = ConnectHandler(
                    device_type="cisco_ios",
                    host=entry["address"],
                    port=entry["port"],
                    **login,
                    **options,
                )
                self.assertIn(DEVICE_HOSTNAME, connection.find_prompt())
                connection.disconnect()
            # Its other ports: the device itself, or the tunnel's.
            other = self.bastion.port
            self.assertEqual(open_.endpoint(hosts["old/r1.yaml"], other), ("127.0.0.1", other))
            behind = open_.hosts["old/behind.yaml"]
            self.assertEqual(open_.endpoint(hosts["old/behind.yaml"], other)[1], behind["extra_ports"][other])
            own = Path(behind["known_hosts"]).read_text(encoding="utf-8")
            extra = Path(behind["extra_known_hosts"]).read_text(encoding="utf-8")
            self.assertNotIn(f"127.0.0.1 {self.server.old_router_key}", own.splitlines())
            self.assertIn(f"127.0.0.1 {self.server.old_router_key}", extra.splitlines())
        self.assertIsNone(open_.login("old/r1.yaml"))

    def test_fill_in_from_devices_logs_in_through_enodix(self) -> None:
        """The NAPALM arguments, taken as far as the login: the test device
        answers none of the commands ``get_facts`` types."""
        opened = []

        class Driver:
            def __init__(self, hostname: str, username: str, password: str, timeout: int, optional_args: Dict[str, Any]) -> None:
                self.arguments = dict(optional_args)
                self.connection = ConnectHandler(
                    device_type="cisco_ios",
                    host=hostname,
                    username=username,
                    password=password,
                    **self.arguments,
                )

            def open(self) -> None:
                opened.append(self.connection.find_prompt())

            def get_facts(self) -> Dict[str, Any]:
                return {"model": "old"}

            def close(self) -> None:
                self.connection.disconnect()

        real = enodix.inventory(self.workspace.root, folder="old")
        root = str(self.workspace.root)
        with (
            tempfile.TemporaryDirectory() as folder,
            mock.patch.object(enrich, "inventory", return_value=real),
            mock.patch.object(enrich, "tunnels", lambda **options: enodix.tunnels(root, **options)),
            mock.patch.object(enrich, "credentials", lambda _root, host: enodix.credentials(root, host)),
        ):
            targets = {"hosts": HOSTS, "napalm_drivers": {host: "ios" for host in HOSTS}}
            entries = enrich.collect(targets, Path(folder) / "facts.json", lambda _name: Driver)
        self.assertEqual(entries, [{"id": host, "facts": {"model": "old"}} for host in HOSTS])
        self.assertEqual(len(opened), 2)

    def test_napalm_is_given_the_tunnel(self) -> None:
        self.workspace.write("old/r1.yaml", "address: 127.0.0.1\nplatform: ios\n")
        nr = self.nornir(hosts=["old/r1.yaml"], folder=None)
        host = nr.inventory.hosts["old/r1.yaml"]
        self.assertIn("napalm", host["enodix"]["login_plugins"])
        done = nr.run(napalm_cli, commands=["show version"])
        self.assertFalse(done.failed, [str(one.exception) for one in done.values()])
