"""The outdated SSH algorithms a script's libraries leave out where the
computer's policy forbids them (#496)."""

from __future__ import annotations

from typing import Any, Dict, List, Mapping, Optional

#: The kinds of the export's ``forbidden_algorithms``, by Paramiko's names.
#: ``pubkeys`` (what an RSA login key signs with) is left alone, as the app
#: itself leaves it.
_PARAMIKO_KINDS = {"key_exchange": "kex", "host_key": "keys", "cipher": "ciphers", "mac": "macs"}


def disabled_algorithms(exported: Mapping[str, Any]) -> Optional[Dict[str, List[str]]]:
    """What to give Paramiko's or Netmiko's ``disabled_algorithms`` for the
    hosts of an export (:func:`enodix.inventory`): the outdated algorithms,
    from the app's own list, where the policy of this computer forbids them;
    ``None`` (the libraries' default) where it does not, or when the
    ``enodix-cli`` is too old to say. The Nornir plugin and Fill in from
    devices hand it over by themselves. It keeps a script to the policy; it
    cannot hold one that connects without it."""
    forbidden = exported.get("forbidden_algorithms")
    if not forbidden:
        return None
    return {theirs: list(forbidden.get(ours) or []) for ours, theirs in _PARAMIKO_KINDS.items()}
