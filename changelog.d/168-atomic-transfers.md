Fixed

- A failed or cancelled file transfer no longer loses the file it was
  replacing. An SFTP upload is written under a hidden name beside the target
  and renamed over it when whole (where the device cannot rename over a file,
  the old one is removed just before, and the transfer says so); a download is
  written to a `.part` file and renamed. An SCP upload still writes to the
  final name, since SCP cannot rename, and says so [168].
