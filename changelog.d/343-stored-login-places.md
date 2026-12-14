Security

- A stored password no longer follows a change to the workspace that only
  checked the address before. It now asks first when a host names another
  profile, when a host file this computer has not seen appears (a pull adds
  `evil.yaml`, or `r1.yaml` is renamed outside the app), when a host is
  edited outside the app before its first login (what each host was when
  the workspace was first opened here, or when the app added it, is
  remembered and compared), when a host that
  logged in over SSH would have its password answered over telnet, and when
  telnet over TLS is turned off, whatever the port. The automatic reconnect
  never goes on in clear. A card at the bottom of the window lists every
  stored login that waits, grouped by profile, so a pull that adds many
  hosts takes one click per profile; each yes sends the list as you opened
  it. Jobs and `enodix-cli credentials` leave such hosts out with the
  reason. Places remembered by earlier versions ask once, because they did
  not record the profile; the hosts that never logged in are taken as they
  are on the first open after the update [343].
