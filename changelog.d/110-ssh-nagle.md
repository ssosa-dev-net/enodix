Fixed

- SSH connections send each keystroke at once, with Nagle's algorithm off
  as OpenSSH does for interactive sessions: on a slow link, a key typed
  while an earlier one was still unacknowledged could wait for it, which
  felt like lag. This covers direct connections, the first leg of a jump
  chain and file connections [110].
