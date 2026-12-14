New

- `enodix-cli logins list` and `logins accept` confirm the stored logins
  that wait for a yes, and `enodix-cli proxy-login mark` and `unmark` mark
  a named secret as a proxy login, on a computer that runs only
  `enodix-cli` or the Python package. `logins list` shows what the app's
  card shows, with control and invisible characters made visible, and a
  digest of the listing. `logins accept` asks on the terminal; with nobody
  to ask it takes only that digest, so it confirms exactly what was listed
  and nothing changed since. Both work only for a workspace folder approved
  on this computer, and are refused in a script job and while the app runs
  [387].
