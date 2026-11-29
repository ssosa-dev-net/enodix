Fixed

- A device that refuses the password but offers keyboard-interactive login
  is now asked that way once, as OpenSSH does: an authentication server
  that answers only there (a RADIUS or PAM challenge, a code after the
  password) can be logged in to, and an expired password's request for a
  new one is shown in the pane. The stored password answers a single hidden
  password question; anything else is asked. A connection makes at most one
  password attempt and one keyboard-interactive login, so a wrong stored
  password now counts twice against an account that locks after failures,
  where it counted once [123].
