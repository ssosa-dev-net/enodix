Security

- Masking a configuration no longer hides a word such as `clear`, `md5` or
  `ENC` and leaves the password after it. It also covers more commands
  (RADIUS `server-key`, NHRP, RIP and PIM authentication, NX-OS SNMP users
  with `sha-256`, TerminAttr's `-cvauth=key,`), masks the rest of a line
  after a secret unless it knows the words there, and reports such a line
  under **May hold a secret**. **If you use the git store, look through what
  it has already committed**, its history too: `isis password`,
  `area-password`, `domain-password`, `ip rip authentication string`,
  `ip nhrp authentication`, `server-key`, `hello-authentication`,
  `snmp-server user` with `sha-256`, `-cvauth=key,`, and on platforms you
  added yourself `clear`, `ENC`, `psksecret`, `pre-shared-key key`,
  `ciphertext` and `password=`. Change the passwords you find there: a later
  commit does not remove them from the history. The next run commits the
  hosts whose masked text changed [489].
