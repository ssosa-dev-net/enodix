Security

- On Linux, another user of the same computer could send Enodix a message over
  D-Bus that stopped it, for some seconds each time, from hearing that the
  screen locks or the computer goes to sleep, which lock the vault. The D-Bus
  library it uses is updated to a version that ignores such messages
  (RUSTSEC-2026-0724) [96].
