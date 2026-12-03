New

- Snippet jobs and config backups run on serial consoles whose host
  answers its login from its credential profile: the job wakes the console
  with Enter, logs in with the stored answers and goes on as over SSH.
  Hosts on the same port, in one job or in jobs running at once, take
  turns; a port open in a terminal fails the host before anything is sent.
  At the end the job logs out with the platform's new logout command
  (`logout_command`: `exit`, `quit` on SR Linux), since closing the port
  does not; without one it says the console was left logged in. Pre-flight
  names the console's port and whether it logs out [134].

Changed

- The built-in platform definitions gained a logout command, so a
  workspace that changes a built-in definition is asked to approve it
  again once [134].
