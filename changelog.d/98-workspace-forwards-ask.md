Security

- A workspace's local and dynamic port forwards (`L`, `D`) now ask before
  they open, as its remote forwards do: the session's pane names where this
  computer would listen and what a connection reaches (for a dynamic
  forward, that it is a SOCKS proxy with no login), and nothing listens
  until you open it for the session or always. An "always" is kept on this
  computer, never in the workspace, and covers only that forward exactly as
  written for that host; a changed or added forward asks again. Forwards
  that opened without a question before this release each ask once [98].
