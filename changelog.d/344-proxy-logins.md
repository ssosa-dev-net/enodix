Security

- A named secret is sent to a proxy only if you marked it as a proxy login
  in the Credentials view (when adding it, or with the Proxy box beside it).
  Any other secret a workspace names in `proxy_login`, such as a NetBox
  token kept for scripts, is refused before anything connects. A proxy
  login's first use at a proxy now asks first, naming the proxy, and an
  HTTP proxy is sent the login only after it asks for a Basic one. After
  updating, mark each secret you use as a proxy login once [344].

Security

- A `proxy_command` setting must be plain ASCII: an invisible,
  bidirectional or look-alike character in its program or arguments is
  refused, named by its code point, so the approval card shows exactly
  what runs. A program in a folder whose name is not ASCII must be found
  on the PATH by its bare name or installed elsewhere [344].
