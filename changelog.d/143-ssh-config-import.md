New

- The SSH config import now follows `Include` lines (relative to `~/.ssh`,
  with globs; each included file is listed), turns `User` with its
  `IdentityFile` or the SSH agent into credential profiles you name in the
  preview (a key stays in its file and is never copied; a user with no key uses the agent only when the config shows it), makes `ProxyJump`
  with several hops a chain of jump hosts (a hop that is not a host of the
  file becomes one of its own, built from the lines `ssh` applies to its name; a
  hop user or port that differs makes an entry of its own), and reads legacy
  `KexAlgorithms` and `HostKeyAlgorithms` as Legacy crypto, `LocalForward` and
  `DynamicForward` as port forwards and `ServerAliveInterval` and
  `ServerAliveCountMax` as the keepalive settings. `Match` blocks are still
  listed and left out, with the reason [143].
