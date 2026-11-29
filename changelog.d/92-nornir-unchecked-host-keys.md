Security

- The Nornir plugin now gives an SSH login only to the connection plugins that
  check the device's host key against the keys the app trusts (Netmiko,
  scrapli, NAPALM's `ios` and `nxos_ssh` drivers), and nowhere else. A host the
  app has not trusted a key for gets no login at all, and `nornir_paramiko`,
  NAPALM's other drivers and `nornir_netconf`, which cannot check, get none
  either, so a man in the middle no longer receives the password. Connect to
  the host once in the app and trust its key, or name the host or plugin in
  the new option `allow_unchecked_host_keys`, which gives the login on purpose
  with a warning every time. A script that reads `host.username` or
  `host.password` itself now gets `None` for SSH hosts: read them with
  `host.get_connection_parameters("netmiko")` [92].

Fixed

- The Nornir plugin's host key check no longer refuses a trusted host whose
  address has capital letters, and scrapli accepts a trusted host on a port
  other than 22 [92].
