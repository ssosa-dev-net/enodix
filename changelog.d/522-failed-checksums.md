Fixed

- An upload over SFTP is checked on the device before it replaces anything. A
  file whose checksum differs no longer gets the real name: the damaged copy
  is removed, and a file that was there stays. The exceptions are a device
  that cannot rename, **Overwrite in place**, and a device whose checksum
  command cannot open the hidden temporary file: there the file is checked
  once it has its name, as before [522].
- Running a file job again no longer counts a damaged file as done. A file
  already there with the same size is checked with the platform's checksum
  command first, and a different checksum fails the host. Where it cannot be
  checked, the host's output says "same size, not verified" [522].
- Synchronise no longer copies back a file whose upload failed its checksum,
  or is still being checked: it is sent again, or listed as left alone [522].
