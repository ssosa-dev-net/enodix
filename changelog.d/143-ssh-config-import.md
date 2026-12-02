New

- The SSH config import now follows `Include` lines (relative to `~/.ssh`,
  with globs; each included file is listed), turns `User` with its
  `IdentityFile` or the SSH agent into credential profiles you name in the
  preview (a key stays in its file and is never copied), makes `ProxyJump`
  with several hops a chain of jump hosts (a hop that is not a host of the
  file becomes one of its own, with its user and port), and reads legacy
  `KexAlgorithms` and `HostKeyAlgorithms` as Legacy crypto, `LocalForward` and
  `DynamicForward` as port forwards and `ServerAliveInterval` and
  `ServerAliveCountMax` as the keepalive settings. `Match` blocks are still
  listed and left out, with the reason [143].
