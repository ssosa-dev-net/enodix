Fixed

- Two names in one mapping that are the same number but are written
  differently, such as the groups `65000.1` and `65000.10` of a Nornir or
  Ansible inventory, no longer make the file unreadable. The same holds for
  custom fields and other keys in a workspace file [623].
