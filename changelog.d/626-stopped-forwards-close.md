Fixed

- Stopping a port forward now ends its connections on the device too. The
  device kept them open until the session ended, and went on sending the rest
  of a stopped download over the SSH connection [626].
