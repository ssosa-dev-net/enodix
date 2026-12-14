Fixed

- SSH config import: an `Include` inside a `Host` block now applies only to
  the names of that block, as in `ssh`, so its lines no longer reach every
  other host; a `ProxyJump` with a token such as `%h` is refused with why,
  and a host whose first proxy line is a `ProxyCommand` gets no jump host
  from a later wildcard `ProxyJump` and is listed [361].
