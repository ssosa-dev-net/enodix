New

- A credential profile can log in with the key file of a security key (a
  YubiKey or another FIDO2 key; `ed25519-sk` and `ecdsa-sk`), without an SSH
  agent. When the device accepts the key, the app asks you to touch it:
  through the Windows Security window on Windows, through OpenSSH's
  `ssh-sk-helper` on Linux. Jobs leave such hosts out and say why, as nobody
  may be there to touch the key; behind a jump host with such a key they run
  while the app is logged in to it [124].
