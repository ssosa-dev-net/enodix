"""The Nornir inventory plugin against the built binary and the fixture
workspace: hosts, groups (folders), data (tags, custom fields), limits,
logins from each kind of profile, jump hosts, and named secrets."""

from __future__ import annotations

import os
import subprocess
import threading
import unittest
from pathlib import Path
from typing import Any, List
from unittest import mock

from nornir import InitNornir
from nornir.core.filter import F
from nornir.core.inventory import Inventory

import enodix
from enodix import _cli
from enodix.nornir import EnodixInventory, _logins

from support import SCOPE, BridgeTest

ALL_HOSTS = {
    "Madrid/Lab/lab-sw1.yaml",
    "Madrid/core-r1.yaml",
    "bastion.yaml",
    "devices/r-agent.yaml",
    "devices/r-key.yaml",
    "devices/r-missing.yaml",
    "devices/r-pass.yaml",
}


class Inventories(BridgeTest):
    def load(self, **options: object) -> Inventory:
        return EnodixInventory(str(self.workspace.root), **options).load()  # type: ignore[arg-type]

    def test_hosts_groups_and_data(self) -> None:
        with self.assertLogs("enodix", "WARNING"):
            inventory = self.load(credentials=False)
        self.assertEqual(set(inventory.hosts), ALL_HOSTS)
        self.assertEqual(set(inventory.groups), {"Madrid", "Madrid/Lab", "devices"})

        lab = inventory.groups["Madrid/Lab"]
        self.assertEqual([group.name for group in lab.groups], ["Madrid"])
        self.assertEqual(lab.data, {"tags": ["lab"], "description": "Madrid lab"})
        self.assertEqual(inventory.groups["Madrid"].data["description"], "Madrid DC")
        # What the app's Nornir import reads back as folders (#255): a group
        # below another is named `<parent>/<its folder>`; one at the root has
        # no parent and no `/`.
        for name, group in inventory.groups.items():
            parents = [parent.name for parent in group.groups]
            if "/" in name:
                parent, folder = name.rsplit("/", 1)
                self.assertEqual(parents, [parent], name)
                self.assertTrue(folder and "/" not in folder, name)
            else:
                self.assertEqual(parents, [], name)

        core = inventory.hosts["Madrid/core-r1.yaml"]
        self.assertEqual(core.hostname, "10.1.0.1")
        self.assertEqual(core.port, 2222)
        self.assertEqual(core.platform, "arista_eos")
        self.assertEqual([group.name for group in core.groups], ["Madrid"])
        self.assertIsNone(core.username)
        self.assertEqual(sorted(core["tags"]), ["acme", "core", "edge", "madrid"])
        self.assertEqual(core["owner"], "noc")
        self.assertEqual(core["circuit"], "CID-1")
        self.assertEqual(core["site"], "MAD")
        self.assertEqual(core["role"], "router")
        # A built-in field wins over a custom field of the same name.
        self.assertEqual(core["vendor"], "arista")
        self.assertEqual(core["enodix"]["custom"]["vendor"], "not-the-vendor")
        # A secret-named custom field never reaches the inventory.
        self.assertNotIn("snmp_community", core.data)
        self.assertNotIn("snmp_community", core["enodix"]["custom"])
        self.assertEqual(core["enodix"]["withheld"], ["custom.snmp_community"])
        self.assertEqual(core["enodix"]["name"], "CORE-R1")
        self.assertEqual(core["enodix"]["folders"], ["Madrid"])
        self.assertEqual(core["enodix"]["settings"]["environment"], "production")

        bastion = inventory.hosts["bastion.yaml"]
        self.assertEqual(list(bastion.groups), [])
        self.assertEqual(bastion.port, 22)
        self.assertIsNone(bastion.platform)

        # Group data is inherited where the host has none.
        self.assertEqual(inventory.hosts["Madrid/Lab/lab-sw1.yaml"]["description"], "Madrid lab")

    def test_nornir_filters_on_tags_and_custom_fields(self) -> None:
        # By the plugin's registered name: the wheel's entry point.
        with self.assertLogs("enodix", "WARNING"):
            nr = InitNornir(
                inventory={
                    "plugin": "EnodixInventory",
                    "options": {"workspace": str(self.workspace.root), "credentials": False},
                },
                logging={"enabled": False},
            )
        self.assertEqual(set(nr.filter(F(tags__contains="edge")).inventory.hosts), {"Madrid/core-r1.yaml"})
        self.assertEqual(set(nr.filter(owner="noc").inventory.hosts), {"Madrid/core-r1.yaml"})
        self.assertEqual(
            set(nr.filter(F(groups__contains="Madrid")).inventory.hosts),
            {"Madrid/core-r1.yaml"},
        )
        self.assertEqual(
            set(nr.filter(F(has_parent_group="Madrid")).inventory.hosts),
            {"Madrid/core-r1.yaml", "Madrid/Lab/lab-sw1.yaml"},
        )

    def test_limited_to_a_folder_a_filter_or_hosts(self) -> None:
        with self.assertLogs("enodix", "WARNING"):
            madrid = self.load(folder="Madrid", credentials=False)
        self.assertEqual(set(madrid.hosts), {"Madrid/core-r1.yaml", "Madrid/Lab/lab-sw1.yaml"})
        self.assertEqual(set(madrid.groups), {"Madrid", "Madrid/Lab"})

        with self.assertLogs("enodix", "WARNING"):
            edge = self.load(filter="edge", credentials=False)
        self.assertEqual(set(edge.hosts), {"Madrid/core-r1.yaml"})

        chosen = self.load(hosts=["bastion.yaml", "devices/r-pass.yaml"], credentials=False)
        self.assertEqual(list(chosen.hosts), ["bastion.yaml", "devices/r-pass.yaml"])
        self.assertEqual(set(chosen.groups), {"devices"})

        self.assertEqual(list(self.load(hosts="bastion.yaml").hosts), ["bastion.yaml"])

    def test_no_host_named_is_an_error_not_every_host(self) -> None:
        root = self.workspace.root
        for none in ([], (), iter(())):
            with self.subTest(hosts=none):
                with self.assertRaisesRegex(ValueError, "names no host"):
                    enodix.inventory(root, hosts=none)
        with self.assertRaisesRegex(ValueError, "names no host"):
            enodix.tunnels(root, hosts=[])
        self.assertEqual(enodix.host_credentials(root, []), {})
        self.assertGreater(len(enodix.inventory(root, hosts=None)["hosts"]), 1)

    def test_hosts_given_as_a_generator_limit_the_tunnels_too(self) -> None:
        behind = "Madrid/core-r1.yaml"
        with mock.patch.object(enodix.nornir, "tunnels", side_effect=enodix.EnodixError("not here")) as tunnels:
            with mock.patch.object(enodix.nornir, "_logins", return_value={}):
                inventory = self.load(hosts=(host for host in [behind]))
        self.assertEqual(list(inventory.hosts), [behind])
        self.assertEqual(tunnels.call_args.kwargs["hosts"], [behind])

    def test_unknown_limits_and_workspaces_are_errors(self) -> None:
        with self.assertRaises(enodix.CliFailed) as raised:
            self.load(folder="Lisbon")
        self.assertEqual(raised.exception.status, 1)
        self.assertIn("there is no folder", str(raised.exception))
        self.assertIn("Lisbon", str(raised.exception))

        with self.assertRaises(enodix.CliFailed) as raised:
            self.load(filter="Nothing")
        self.assertIn("saved filters: Edge", str(raised.exception))

        with self.assertRaises(enodix.CliFailed) as raised:
            self.load(hosts=["nope.yaml"])
        self.assertIn("nope.yaml", str(raised.exception))

        with self.assertRaises(enodix.EnodixError):
            EnodixInventory(str(self.workspace.root / "missing")).load()

        with self.assertRaises(ValueError):
            enodix.inventory(self.workspace.root, folder="Madrid", filter="Edge")

    def test_hosts_behind_jump_hosts_are_marked(self) -> None:
        with self.assertLogs("enodix", "WARNING") as logged:
            inventory = self.load(credentials=False)
        core = inventory.hosts["Madrid/core-r1.yaml"]["enodix"]
        self.assertEqual(core["jump_hosts"], ["bastion.yaml"])
        self.assertTrue(core["behind_jump_host"])
        lab = inventory.hosts["Madrid/Lab/lab-sw1.yaml"]["enodix"]
        self.assertEqual(lab["jump_hosts"], [])
        self.assertIn("gone.yaml", lab["jump_chain_error"])
        self.assertTrue(lab["behind_jump_host"])
        for direct in ("bastion.yaml", "devices/r-pass.yaml"):
            self.assertFalse(inventory.hosts[direct]["enodix"]["behind_jump_host"])
            self.assertIsNone(inventory.hosts[direct]["enodix"]["tunnel_error"])
        # Without credentials no tunnel is opened (test_tunnels.py has them).
        self.assertIsNone(core["tunnel"])
        self.assertIn("tunnels off", core["tunnel_error"])
        [warning] = [line for line in logged.output if "could not be tunnelled" in line]
        self.assertIn("Madrid/core-r1.yaml", warning)
        self.assertIn("Madrid/Lab/lab-sw1.yaml", warning)
        self.assertNotIn("bastion.yaml,", warning)


HOST_KEY_OPTIONS = {
    "ssh_strict",
    "system_host_keys",
    "alt_host_keys",
    "alt_key_file",
    "auth_strict_key",
    "ssh_known_hosts_file",
}


def login_extras(host: object, library: str) -> dict:
    """A host's connection extras for a library without the host-key
    options, which are not what these tests are about."""
    extras = dict(host.get_connection_parameters(library).extras or {})  # type: ignore[attr-defined]
    if library == "napalm":
        extras["optional_args"] = {
            key: value for key, value in extras["optional_args"].items() if key not in HOST_KEY_OPTIONS
        }
        return extras
    return {key: value for key, value in extras.items() if key not in HOST_KEY_OPTIONS}


class Logins(BridgeTest):
    def setUp(self) -> None:
        super().setUp()
        # The login only goes to a host whose key the app trusts.
        self.trust_device()

    def load(self, *hosts: str) -> Inventory:
        return EnodixInventory(str(self.workspace.root), hosts=list(hosts)).load()

    def test_a_host_reached_directly_is_checked_against_the_keys_the_app_trusts(self) -> None:
        port = self.server.device_port
        (self.workspace.data / "known_hosts").write_text(
            f"[127.0.0.1]:{port} {self.server.device_key}\n", encoding="utf-8"
        )
        self.workspace.write("devices/new.yaml", "address: 192.0.2.44\n")
        # Written before the first load: a host file added after it would be
        # new to this computer, and its stored login withheld (#343).
        self.workspace.write("devices/n.yaml", "address: 127.0.0.1\nplatform: ios\n")
        with self.assertLogs("enodix", "WARNING") as logged:
            inventory = self.load("devices/r-pass.yaml", "devices/new.yaml")
        trusted = inventory.hosts["devices/r-pass.yaml"]
        self.assertTrue(trusted["enodix"]["host_key_checked"])
        napalm_host = self.load("devices/n.yaml").hosts["devices/n.yaml"]
        for library, host in (("netmiko", trusted), ("napalm", napalm_host)):
            extras = host.get_connection_parameters(library).extras or {}
            options = extras.get("optional_args", extras) if library == "napalm" else extras
            self.assertTrue(options["ssh_strict"], library)
            self.assertFalse(options["system_host_keys"], library)
            known = Path(options["alt_key_file"]).read_text(encoding="utf-8")
            self.assertIn(f"[127.0.0.1]:{port} {self.server.device_key}", known)
        scrapli = trusted.get_connection_parameters("scrapli").extras or {}
        self.assertTrue(scrapli["auth_strict_key"])
        # A host the app has never trusted a key for is said to be unchecked.
        new = inventory.hosts["devices/new.yaml"]
        self.assertFalse(new["enodix"]["host_key_checked"])
        netmiko = new.get_connection_parameters("netmiko").extras or {}
        self.assertNotIn("alt_key_file", netmiko)
        [warning] = [line for line in logged.output if "no host key the app trusts" in line]
        self.assertIn("devices/new.yaml", warning)
        self.assertNotIn("devices/r-pass.yaml", warning)

    def test_a_password_profile_hands_over_username_and_password(self) -> None:
        lab = self.server.profile("lab")
        host = self.load("devices/r-pass.yaml").hosts["devices/r-pass.yaml"]
        # The login is in the connection options of the plugins that check
        # the key, not on the host (every plugin would read it there).
        self.assertIsNone(host.username)
        self.assertIsNone(host.password)
        self.assertEqual(host["enodix"]["login"], "password")
        self.assertEqual(host["enodix"]["login_plugins"], ["netmiko", "scrapli"])
        netmiko = host.get_connection_parameters("netmiko")
        self.assertEqual(netmiko.username, lab["username"])
        self.assertEqual(netmiko.password, lab["auth"]["password"])
        self.assertEqual(login_extras(host, "netmiko"), {"secret": lab["enable_secret"]})
        scrapli = host.get_connection_parameters("scrapli")
        self.assertEqual(scrapli.password, lab["auth"]["password"])
        self.assertEqual(login_extras(host, "scrapli"), {"auth_secondary": lab["enable_secret"]})
        # Secrets stay out of the data, which scripts print.
        self.assertNotIn(lab["auth"]["password"], repr(host.data))

    def test_a_key_profile_hands_over_the_key_file_and_passphrase(self) -> None:
        keys = self.server.profile("keys")
        host = self.load("devices/r-key.yaml").hosts["devices/r-key.yaml"]
        self.assertIsNone(host.username)
        self.assertEqual(host.get_connection_parameters("netmiko").username, keys["username"])
        self.assertIsNone(host.get_connection_parameters("netmiko").password)
        self.assertEqual(host["enodix"]["login"], "private_key")
        # NAPALM only on a Netmiko-based driver: the platform here is not one.
        self.assertNotIn("napalm", host.connection_options)
        self.workspace.write(
            "devices/n-key.yaml", "address: 127.0.0.1\nplatform: ios\ncredential_profile: keys\n"
        )
        host = self.load("devices/n-key.yaml").hosts["devices/n-key.yaml"]
        key_file = keys["auth"]["key_file"]
        passphrase = keys["auth"]["passphrase"]
        self.assertEqual(
            login_extras(host, "netmiko"),
            {"use_keys": True, "key_file": key_file, "passphrase": passphrase},
        )
        self.assertEqual(
            login_extras(host, "scrapli"),
            {"auth_private_key": key_file, "auth_private_key_passphrase": passphrase},
        )
        self.assertEqual(
            login_extras(host, "napalm"),
            {"optional_args": {"use_keys": True, "key_file": key_file, "passphrase": passphrase}},
        )

    def test_an_agent_profile_hands_over_nothing_secret(self) -> None:
        host = self.load("devices/r-agent.yaml").hosts["devices/r-agent.yaml"]
        self.assertEqual(
            host.get_connection_parameters("netmiko").username, self.server.profile("agent")["username"]
        )
        self.assertIsNone(host.password)
        self.assertEqual(host["enodix"]["login"], "agent")
        self.assertEqual(
            login_extras(host, "netmiko"),
            {"allow_agent": True},
        )

    def test_a_host_without_a_profile_has_no_login(self) -> None:
        host = self.load("bastion.yaml").hosts["bastion.yaml"]
        self.assertIsNone(host.username)
        self.assertIsNone(host.password)
        self.assertIsNone(host["enodix"]["login"])

    def test_a_profile_not_set_up_stops_the_load_and_says_which(self) -> None:
        with self.assertRaises(enodix.EnodixError) as raised:
            self.load("devices/r-pass.yaml", "devices/r-missing.yaml")
        message = str(raised.exception)
        self.assertIn("devices/r-missing.yaml", message)
        self.assertIn("nowhere", message)
        self.assertIn("credentials=False", message)

    def test_one_run_checks_every_host_by_itself(self) -> None:
        self.workspace.write("devices/r-pass2.yaml", "address: 127.0.0.2\n")
        with mock.patch("enodix._cli.subprocess.run", wraps=subprocess.run) as started:
            inventory = EnodixInventory(
                str(self.workspace.root),
                hosts=["devices/r-pass.yaml", "devices/r-pass2.yaml", "devices/r-key.yaml"],
                allow_unchecked_host_keys=["devices/r-pass2.yaml"],
            ).load()
        asked = [call.args[0] for call in started.call_args_list if "credentials" in call.args[0]]
        # One run of the binary, naming each host (#395): not one per profile.
        self.assertEqual(len(asked), 1)
        self.assertEqual(
            [part for part in asked[0] if part.startswith("devices/")],
            ["devices/r-pass.yaml", "devices/r-pass2.yaml", "devices/r-key.yaml"],
        )
        first, second, _ = inventory.hosts.values()
        password = self.server.profile("lab")["auth"]["password"]
        self.assertEqual(first.get_connection_parameters("netmiko").password, password)
        self.assertEqual(second.get_connection_parameters("netmiko").password, password)

    def test_a_host_of_a_shared_profile_that_waits_stops_the_load(self) -> None:
        # r-pass and r-pass2 share the profile lab, and both are seen here.
        self.workspace.write("devices/r-pass2.yaml", "address: 127.0.0.2\n")
        both = ["devices/r-pass.yaml", "devices/r-pass2.yaml"]
        loaded = EnodixInventory(
            str(self.workspace.root), hosts=both, allow_unchecked_host_keys=both
        ).load()
        self.assertEqual(len(loaded.hosts), 2)
        # A pull moves r-pass2: it waits for a yes, and r-pass's answer is
        # not handed to it (#395).
        self.workspace.write("devices/r-pass2.yaml", "address: 203.0.113.9\n")
        with self.assertRaises(enodix.LoginsRefused) as raised:
            EnodixInventory(str(self.workspace.root), hosts=both).load()
        self.assertEqual(list(raised.exception.refused), ["devices/r-pass2.yaml"])
        reason = raised.exception.refused["devices/r-pass2.yaml"]
        self.assertIn("203.0.113.9", reason)
        self.assertIn("enodix-cli logins accept", reason)
        message = str(raised.exception)
        self.assertIn("devices/r-pass2.yaml", message)
        self.assertNotIn("devices/r-pass.yaml:", message)
        self.assertNotIn(self.server.profile("lab")["auth"]["password"], message)
        # The same answers, host by host, without Nornir.
        answers = enodix.host_credentials(self.workspace.root, both)
        self.assertEqual(answers["devices/r-pass.yaml"]["login"]["username"], self.server.profile("lab")["username"])
        self.assertIsNone(answers["devices/r-pass.yaml"]["refused"])
        self.assertIsNone(answers["devices/r-pass2.yaml"]["login"])
        self.assertEqual(answers["devices/r-pass2.yaml"]["refused"], reason)

    def older_binary(self, store_fails_for: str = "") -> "mock._patch[Any]":
        """The binary as one older than ``credentials --host`` answers (exit
        2 for that form), the one-host form run for real; for the host
        ``store_fails_for`` its store fails, as when the app says no."""
        real = subprocess.run

        def answer(command: List[str], *args: Any, **kwargs: Any) -> Any:
            if "credentials" in command and any(part.startswith("--host") for part in command):
                return subprocess.CompletedProcess(
                    command, 2, b"", b'enodix-cli: unknown option "--host"\n'
                )
            if "credentials" in command and store_fails_for in command:
                return subprocess.CompletedProcess(
                    command,
                    1,
                    b"",
                    b"enodix-cli: error: the credential store failed: the app refused to give it out\n",
                )
            return real(command, *args, **kwargs)

        return mock.patch("enodix._cli.subprocess.run", side_effect=answer)

    def asked_one_by_one(self, started: Any) -> List[str]:
        return [
            call.args[0][-1]
            for call in started.call_args_list
            if "credentials" in call.args[0] and not any(part.startswith("--host") for part in call.args[0])
        ]

    def test_an_older_binary_is_asked_host_by_host_each_checked(self) -> None:
        self.workspace.write("devices/r-pass2.yaml", "address: 127.0.0.2\n")
        both = ["devices/r-pass.yaml", "devices/r-pass2.yaml"]
        enodix.host_credentials(self.workspace.root, both)
        self.workspace.write("devices/r-pass2.yaml", "address: 203.0.113.9\n")
        with self.older_binary() as started:
            answers = enodix.host_credentials(
                self.workspace.root, ["devices\\r-pass.yaml", "devices/r-pass2.yaml", "devices/r-missing.yaml"]
            )
        self.assertEqual(
            self.asked_one_by_one(started), ["devices/r-pass.yaml", "devices/r-pass2.yaml", "devices/r-missing.yaml"]
        )
        # Keyed as the batched form keys them: "/" between folders.
        self.assertEqual(list(answers), ["devices/r-pass.yaml", "devices/r-pass2.yaml", "devices/r-missing.yaml"])
        self.assertEqual(answers["devices/r-pass.yaml"]["login"]["username"], self.server.profile("lab")["username"])
        self.assertIsNone(answers["devices/r-pass2.yaml"]["login"])
        self.assertIn("203.0.113.9", answers["devices/r-pass2.yaml"]["refused"])
        self.assertIn("is not set up on this computer", answers["devices/r-missing.yaml"]["refused"])

    def test_an_older_binary_s_store_failure_or_unknown_host_stops_at_once(self) -> None:
        ids = ["devices/r-pass.yaml", "devices/r-key.yaml", "devices/r-agent.yaml"]
        with self.older_binary(store_fails_for="devices/r-key.yaml") as started:
            with self.assertRaises(enodix.CliFailed) as raised:
                enodix.host_credentials(self.workspace.root, ids)
        self.assertEqual(raised.exception.status, 1)
        self.assertIn("the credential store failed", str(raised.exception))
        # Nobody is asked for the hosts after it.
        self.assertEqual(self.asked_one_by_one(started), ids[:2])
        with self.older_binary() as started:
            with self.assertRaises(enodix.CliFailed) as raised:
                enodix.host_credentials(self.workspace.root, ["nope.yaml", "devices/r-pass.yaml"])
        self.assertIn("there is no host nope.yaml", str(raised.exception))
        self.assertEqual(self.asked_one_by_one(started), ["nope.yaml"])

    def test_an_unknown_host_stops_the_load_with_the_hint(self) -> None:
        exported = enodix.inventory(self.workspace.root, hosts=["devices/r-pass.yaml"])
        exported["hosts"][0]["id"] = "devices/gone.yaml"
        with self.assertRaises(enodix.CliFailed) as raised:
            _logins(exported)
        self.assertEqual(raised.exception.status, 1)
        self.assertIn("there is no host devices/gone.yaml", str(raised.exception))
        self.assertIn("credentials=False", str(raised.exception))

    def test_many_hosts_are_asked_in_runs_short_enough_for_a_command_line(self) -> None:
        ids = [f"devices/{'x' * 40}-{number}.yaml" for number in range(250)]
        for host in ids:
            self.workspace.write(host, "address: 127.0.0.1\n")
        with mock.patch("enodix._cli.subprocess.run", wraps=subprocess.run) as started:
            answers = enodix.host_credentials(self.workspace.root, ids)
        runs = [call.args[0] for call in started.call_args_list if "credentials" in call.args[0]]
        self.assertGreater(len(runs), 1)
        self.assertTrue(all(len(" ".join(command)) < 16000 for command in runs))
        self.assertEqual(list(answers), ids)
        self.assertTrue(all(answer["login"] for answer in answers.values()))

    def test_the_agent_serves_this_workspace_s_scope(self) -> None:
        self.assertEqual(self.server.agent["scope"], SCOPE)


class DashedNames(BridgeTest):
    """Names that start with ``-`` reach the binary as names (after ``--``
    or as ``--option=<value>``), never as options."""

    def test_a_folder_a_host_and_a_workspace_named_with_a_dash(self) -> None:
        self.workspace.write("-old/r9.yaml", "address: 192.0.2.9\n")
        # The device's port from the start: a stored password does not follow a
        # host to a new address or port unasked (#93).
        self.workspace.write("-spare.yaml", f"address: 127.0.0.1\nport: {self.server.device_port}\ncredential_profile: lab\n")
        root = self.workspace.root
        self.assertEqual(
            [host["id"] for host in enodix.inventory(root, folder="-old")["hosts"]], ["-old/r9.yaml"]
        )
        self.assertEqual(
            [host["id"] for host in enodix.inventory(root, hosts=["-spare.yaml"])["hosts"]], ["-spare.yaml"]
        )
        login = enodix.credentials(root, "-spare.yaml")
        self.assertEqual(login["username"], self.server.profile("lab")["username"])
        self.trust_device()
        inventory = EnodixInventory(str(root), hosts=["-spare.yaml"]).load()
        self.assertEqual(
            inventory.hosts["-spare.yaml"].get_connection_parameters("netmiko").username, login["username"]
        )
        # A workspace folder given by a relative name that starts with -.
        previous = os.getcwd()
        os.chdir(root.parent)
        self.addCleanup(os.chdir, previous)
        os.rename(root, root.parent / "-lab")
        self.addCleanup(os.rename, root.parent / "-lab", root)
        self.assertIn("-spare.yaml", [host["id"] for host in enodix.inventory("-lab")["hosts"]])

    def test_a_secret_named_with_a_dash_is_looked_for_by_that_name(self) -> None:
        with self.assertRaises(enodix.CliFailed) as raised:
            enodix.secret(self.workspace.root, "-ro")
        # Looked for (status 1), not refused as an option (status 2).
        self.assertEqual(raised.exception.status, 1, raised.exception.reason)
        self.assertIn("there is no secret called -ro", str(raised.exception))


class Secrets(BridgeTest):
    def test_a_named_secret_is_read_by_name(self) -> None:
        expected = self.server.agent["secrets"]["netbox-token"]
        self.assertEqual(enodix.secret(self.workspace.root, "netbox-token"), expected)
        self.assertEqual(enodix.secret(str(self.workspace.root), "NETBOX-TOKEN"), expected)

    def test_an_unknown_secret_is_an_error(self) -> None:
        with self.assertRaises(enodix.CliFailed) as raised:
            enodix.secret(self.workspace.root, "nothing")
        self.assertIn("there is no secret called nothing", str(raised.exception))


class Approvals(BridgeTest):
    """The user's yes is proven by the approval the app hands out (#95):
    the package keeps it in memory only and gives it to each run of the
    binary on its standard input."""

    def questions(self) -> int:
        log = self.workspace.data / "agent-questions.txt"
        return len(log.read_text(encoding="utf-8").splitlines()) if log.exists() else 0

    def test_a_script_is_asked_once_and_keeps_the_approval_in_memory_only(self) -> None:
        root = self.workspace.root
        with mock.patch("enodix._cli.subprocess.run", wraps=subprocess.run) as started:
            # Nornir's threads, all at once: one question.
            answers = []
            threads = [
                threading.Thread(target=lambda: answers.append(enodix.credentials(root, "devices/r-pass.yaml")))
                for _ in range(4)
            ]
            for thread in threads:
                thread.start()
            for thread in threads:
                thread.join()
            self.assertEqual(len(answers), 4)
            self.assertEqual(enodix.secret(root, "netbox-token"), self.server.agent["secrets"]["netbox-token"])
        self.assertEqual(self.questions(), 1)
        approval = _cli._APPROVAL
        self.assertIsNotNone(approval)
        assert approval is not None
        self.assertEqual(len(approval), 64)
        # Never in what the script gets, the environment or a command line;
        # only on the binary's standard input.
        for answer in answers:
            self.assertNotIn("approval", answer)
        self.assertFalse(any(approval in value for value in os.environ.values()))
        for call in started.call_args_list:
            command = call.args[0]
            self.assertEqual(command[1:3], [_cli.TEST_RUN_OPTION, _cli.APPROVAL_OPTION])
            self.assertFalse(any(approval in part for part in command))
            self.assertIsNone(call.kwargs.get("env"))
        self.assertTrue(any(approval.encode() in (call.kwargs.get("input") or b"") for call in started.call_args_list))

        # Another script (nothing held): asked, and its own approval.
        _cli._APPROVAL = None
        enodix.credentials(root, "devices/r-pass.yaml")
        self.assertEqual(self.questions(), 2)
        self.assertNotEqual(_cli._APPROVAL, approval)
        # A wrong one: asked again, and replaced.
        _cli._APPROVAL = "0" * 64
        enodix.credentials(root, "devices/r-pass.yaml")
        self.assertEqual(self.questions(), 3)
        self.assertNotEqual(_cli._APPROVAL, "0" * 64)

    def test_a_script_job_sends_no_approval(self) -> None:
        _cli._APPROVAL = "1" * 64
        with mock.patch.dict(os.environ, {_cli.AGENT_TOKEN_VARIABLE: "2" * 64}):
            with mock.patch("enodix._cli.subprocess.run", wraps=subprocess.run) as started:
                with self.assertRaises(enodix.CliFailed):
                    enodix.credentials(self.workspace.root, "devices/r-pass.yaml")
        command = started.call_args.args[0]
        self.assertNotIn(_cli.APPROVAL_OPTION, command)
        self.assertIsNone(started.call_args.kwargs.get("input"))
        self.assertEqual(self.questions(), 0)


if __name__ == "__main__":
    unittest.main()
