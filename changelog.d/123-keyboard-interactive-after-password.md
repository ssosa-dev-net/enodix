Fixed

- A device that refuses the password but offers keyboard-interactive login
  is now asked that way once, as OpenSSH does: an authentication server
  that answers only there (a RADIUS or PAM challenge, a code after the
  password) can be logged in to, and an expired password's request for a
  new one is shown in the pane. The password answers only a hidden question
  that asks for exactly the login's own password ("Password:", "`<user>`'s
  password:"); anything else, a one-time, new or enable password included,
  is asked. A connection makes at most one password attempt and one
  keyboard-interactive login, so a wrong password, stored or typed, now
  counts twice against an account that locks after failures, where it
  counted once, and a job costs two failures per device [123].
