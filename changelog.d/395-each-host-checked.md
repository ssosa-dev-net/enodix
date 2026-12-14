Security

- The Nornir inventory of the Python package no longer hands a host the
  login fetched for another host of the same credential profile: each host
  is checked by itself (a host file this computer has not seen, a changed
  address, way, proxy or profile), so a host moved by a pull waits for your
  yes like it does in the app. A host whose login is refused stops the load,
  which names every refused host and why. `enodix-cli credentials
<workspace> --host <id>...` answers many hosts in one run, each with its
  login or the reason it is refused, and the package uses it; the new
  `enodix.host_credentials` gives the same answers to scripts [395].
