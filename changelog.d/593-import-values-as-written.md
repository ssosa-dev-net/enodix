Fixed

- A value written without quotes in a Nornir inventory, or in an Ansible
  inventory in YAML, is imported as it is written. `asn: 65000.10` became the
  custom field `65000.1`, another autonomous system, and versions, phone
  numbers, group names and values such as `0x1A2B` or `True` could change the
  same way. Hosts that an earlier version has imported keep the shortened
  value: check those fields, or import the inventory again and replace the
  hosts [593].
