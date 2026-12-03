New

- Snippet jobs and config backups run on serial consoles whose host
  answers its login from its credential profile: the job wakes the console
  with Enter, logs in with the stored answers and goes on as over SSH.
  Hosts on the same port, in one job or in jobs running at once, take
  turns ("Waiting for COM3"); a port open in a terminal fails the host
  before anything is sent, and a terminal cannot open a port a job holds.
  At the end the job logs out, at the console's prompt only, with the
  platform's logout command (`exit` on IOS, EOS and NX-OS; a new
  `logout_command` in platform definitions sets or clears it), since
  closing the port does not; otherwise it says the console may still be
  logged in. Pre-flight names the console's port and whether it logs
  out [134].
