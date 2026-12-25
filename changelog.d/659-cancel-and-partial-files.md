Fixed

- Closing a telnet or raw TCP session during a file transfer reads what the
  device still says, for two seconds at most, before the connection is dropped.
  A device that was just answering could lose the cancel and wait for its own
  timeout [659].
- An SFTP upload that writes over a file in place (a device that cannot rename,
  or **Overwrite in place**) leaves the partial file at its name when it fails
  or is cancelled, as the guide says, and the transfer says so. The app removed
  it, which left no file there at all. **Synchronise** never copies such a file back
  from the device, and sends it again [659].
