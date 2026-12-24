Security

- Masking a configuration no longer hides a word such as `clear`, `md5` or
  `ENC` and leaves the password after it. It also covers more commands (such
  as RADIUS `server-key`, NHRP, RIP and PIM authentication, and TerminAttr's
  `-cvauth=key,`), masks the rest of a line after a secret from the first
  word it does not know, and reports such a line under **May hold a secret**.
  The next run commits the hosts whose masked text changed [489].
- **If you use the git store, look through what it has already committed**,
  its history too, and change the passwords you find: a later commit does
  not remove them from the history. These forms could be left readable.
  Routing: `isis password`, `area-password` and `domain-password` with
  `clear` or `md5`, `isis authentication key`,
  `ip rip authentication string`, `ip nhrp authentication`,
  `hello-authentication`, `authentication mode hmac-sha-256`, OSPFv3 keys
  after `ipsec spi`, `mpls ldp password`, `ip msdp password`,
  `tcp-md5-auth`, `glbp` and `vrrp ... authentication` without `text`.
  Servers: `server-key`, short type 7 keys after `pac key` and
  `client ... key`, `-cvauth=key,`, `-ingestauth=key,`,
  `ntp authentication-key` with an algorithm other than `md5`, `sha1` or
  `sha256` or with Junos's `value`, and a password with `@` or `/` in a URL.
  SNMP: `snmp-server user` with `sha-256`, `sha-384`, `sha-512` or `sha-2`,
  and `snmp mib community-map`. Tunnels and links:
  `authentication local pre-share key 6` and `remote`, `set session-key`,
  `sap pmk`, `shared-key`, `passphrase`, and the numbered `secret 1 7` of an
  EOS shared-secret profile. On platforms you added yourself: `clear`,
  `encrypted`, `ENC`, `psksecret`, `pre-shared-key key`, `ciphertext` and
  `password=` [489].
