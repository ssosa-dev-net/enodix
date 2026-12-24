Fixed

- A value written without quotes in a Nornir inventory, or in an Ansible
  inventory in YAML, is imported as it is written. `asn: 65000.10` became the
  custom field `65000.1`, another autonomous system, and versions, phone
  numbers, names and values such as `0x1A2B` or `True` could change the same
  way. What an earlier version has imported stays shortened. Importing the
  inventory again and replacing the hosts corrects the values and the group
  tags. A host, a group's folder or a custom field whose own name was
  shortened (`1.1` for `1.10`) is made anew beside the old one, which you
  delete yourself [593].
