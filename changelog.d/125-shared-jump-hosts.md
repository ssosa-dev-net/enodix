New

- The connection to a jump host is kept once it is logged in and used again by
  the next session, Files tab, port forward, job or script tunnel through it
  with the same login, so a jump host that wants a one-time code or a touch of
  a security key asks for one, not one per tab. This is on by default: a
  connection stays as long as something uses it and 5 minutes after, which
  Preferences, **Share jump host logins**, changes, down to never. After 12
  hours the next session logs in again; what is open goes on. The header
  says when a session goes over a shared connection, and **Close shared
  connections** ends them all. While one is open, the app reaches the devices
  behind that jump host without asking for its login again; the trust page says
  what that means [125].
- A job's list says which jump hosts are logged in to already and runs the
  hosts behind them. For a jump host whose login has to be answered or needs a
  touch, it offers to log in now, and then counts its hosts. A job, in the app
  or with `enodix-cli`, logs in to a jump host once instead of once for each
  host [125].
