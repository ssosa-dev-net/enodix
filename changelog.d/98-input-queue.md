Security

- A device that stops reading input can no longer make the app keep
  everything typed or pasted to it. A session now holds at most 16 MiB of
  input the device has not taken, and refuses more. A paste waits for the
  device line by line instead, so a large paste to a slow device still
  arrives whole; closing the tab or Disconnect stops it at once, and says
  how many lines were not sent [98].
