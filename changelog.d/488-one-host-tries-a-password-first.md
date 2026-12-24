Security

- A wrong password no longer goes to every host of a job, which could lock
  an account that all of them share (TACACS+, RADIUS, Active Directory).
  Until one host has accepted a credential profile's password, one host at a
  time is sent it. If that host refuses it, the others are not tried and say
  so, as in "Not tried: r1 refused the password". When the devices have
  accounts of their own, **Go on anyway** (in the pre-flight, the job's
  results and the run) logs in to every host, and so does `--go-on-anyway`
  in `enodix-cli run` and `backup` [488].
- The same goes for connecting to many hosts at once: **Connect to all
  hosts** on a folder, **Connect** on a selection, and the tabs of a
  restored layout. A host you connect to on its own is always tried [488].
- A schedule no longer sends a refused password again each time it runs.
  Its hosts show as not tried until you change the credential profile, or
  run the job yourself and a device accepts the password [488].

Changed

- A job sends a password in the way the device took it before (the password
  method or keyboard-interactive), so a wrong one counts once per device
  and not twice. The app remembers the way for each device, never the
  password [488].
- `enodix-cli run` and `backup` exit with 1 when hosts were not tried, and
  their JSON has the new host state `notTried` with its `reason` [488].
