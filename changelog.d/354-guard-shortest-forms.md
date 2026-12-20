Changed

- The command guard asks about shorter forms of each platform's
  destructive commands. For EOS, FRR, Junos and SR Linux these are the
  forms the lab's devices accept (cEOS 4.36.0.1F, FRR 10.2.1, cJunos
  Evolved 25.4R1.13, SR Linux 24.10.1); for IOS and NX-OS they follow each
  vendor's documentation of abbreviations. On IOS `er st` and `erase` with
  anything after it, `fo flash:` and `fa`; on Junos `req sy r`, `req sy h`,
  `req sy po`, `l f` and `res ro`; on EOS `z c`, `conf r`, `cle bg *` and
  `no router bg`, and `zerotouch disable` (it reloads the switch); on FRR
  `c ip b *`, `cl b *` and `no router bg`; on NX-OS `format`. On a host
  with no platform, `format` still counts from `form`, so a shell's `for`
  loop is not asked about [354].
