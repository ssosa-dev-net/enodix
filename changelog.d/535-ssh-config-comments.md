Fixed

- **Import from SSH config** leaves out a comment at the end of a line, as
  `ssh` does. `Host sw1 # core switch` was imported as three hosts more, a
  `ProxyJump` or a `LocalForward` with a comment was left out, and old
  algorithms with one did not turn **Legacy crypto** on. It also reads
  `ServerAliveInterval` times with units, such as `1m` or `2h30m`, and values
  in single quotes [535].
