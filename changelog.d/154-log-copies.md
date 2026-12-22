New

- Session logs can also go elsewhere: **Copy logs to** (Preferences, Session
  logs) copies each finished log and the record of hashes to a folder, for
  example on a file server, and catches up when it was away. **Syslog
  server** sends each line as it is written, over TLS, TCP or UDP (RFC 5424).
  `enodix-cli logs check --copy` checks such a folder. A target that does not
  answer never holds a session up, and a log that cannot be copied no other
  one; Preferences and Today say so. Both are off until you set them, on this
  computer: a workspace cannot [154].
