Fixed

- An SSH agent profile's chosen key, and **Only this key**, now hold
  outside the app's own SSH too. The system ssh tab gives OpenSSH the key's
  public half (with `IdentitiesOnly=yes` for **Only this key**), and the
  Python bridge (Nornir, Netmiko, NAPALM, host enrichment) gives paramiko
  that key alone or first, so a device that locks an account after a few
  refused keys is no longer offered every key the agent holds. With **Only
  this key** and a key the agent does not hold, the tab ends before ssh
  starts and a script's host gets no login. An agent profile that names no
  key no longer passes Netmiko `use_keys`, which made it refuse to start
  [262].
