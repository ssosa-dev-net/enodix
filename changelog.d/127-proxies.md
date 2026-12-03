New

- Reach a host through a SOCKS5 or HTTP proxy: set the host's or a
  folder's **Proxy** (`proxy: socks5://host:port` or `http://host:port`,
  `off` to connect directly). It carries the connection this computer
  makes, to the host or to its first jump host (whose own proxy counts),
  for sessions, the Files tab, jobs and the tunnels scripts use; scripts
  and the Nornir plugin never reach a proxied host directly. The proxy
  looks the device's name up. A proxy login comes from a named secret
  (`proxy_login`, holding `username:password`), never from the workspace,
  and is sent to the proxy unencrypted, as both kinds of proxy send it. A
  proxy login going to another proxy, or a stored password about to go
  through a new proxy, waits for your yes. The host's details and the
  session's header show `via proxy`, and a proxy that fails is named in the
  error [127].
