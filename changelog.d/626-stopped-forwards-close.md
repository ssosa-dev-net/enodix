Fixed

- Stopping a port forward now ends its connections on the device too. The
  device kept them open until the session ended, and went on sending the rest
  of a stopped download over the SSH connection [626].
- A connection that the device, or a jump host, opens only after a forward or
  a Python script's tunnel gave up waiting for it is closed there. It stayed
  open until the SSH connection ended [626].
