Fixed

- A program that uses a port forward, or a tunnel for a Python script, now
  sees a connection reset when it is cut off: the SSH connection is lost, the
  forward is stopped, or its session is closed before the device has sent
  everything. It saw an ordinary end before, so a download cut short could
  look complete [592].
