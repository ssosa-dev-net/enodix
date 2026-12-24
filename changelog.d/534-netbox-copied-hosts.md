Fixed

- `enodix-cli netbox apply --update` no longer writes a device's address into
  a host file that was copied by hand from the device's own. While two hosts
  carry the same `netbox_id` (or `nautobot_id`), the sync updates neither and
  names both, and so does the list of problems in the Hosts view [534].
