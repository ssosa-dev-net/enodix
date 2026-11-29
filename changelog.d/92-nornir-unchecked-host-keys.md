Security

- The Nornir plugin no longer sends a login to an SSH host whose key the app
  has not trusted: it gets no username, password, key or enable secret (and a
  warning names it) until you connect to it once in the app and trust its key,
  or name it in the new option `allow_unchecked_host_keys`, which brings back
  the old behaviour on purpose, with a warning [92].
