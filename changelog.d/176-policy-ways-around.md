New

- An administrator can close ways around the network's own rules with the
  policy: `agent_forwarding: forbidden`, `port_forwards: forbidden` (local,
  dynamic and remote), `script_tunnels: forbidden` (scripts to devices behind a
  jump host or a proxy), `temporary_servers: forbidden` (TFTP, SFTP and FTP) and
  `shared_jump_logins: forbidden`. `shared_jump_login_minutes` instead limits how
  long one login to a jump host serves new sessions. What is open goes on, but
  gets no new connections and no agent, and a running server stops [176].
