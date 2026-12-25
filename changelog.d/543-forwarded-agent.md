Fixed

- On Windows, with both the OpenSSH agent and Pageant running, agent
  forwarding could give the device the wrong one, even one with no key. The
  agent forwarded is now the one whose key logged you in [543].
- On Windows, each time a device used the forwarded agent, a connection to
  the agent stayed open until the app was closed. It is now closed once the
  device is done [543].
