New

- An upload is **checked on the device**: after it, in the Files tab and for
  each host of a file job, the platform's checksum command is run (`verify /md5 {path}` on IOS, `bash sha256sum {path}` on EOS, `file checksum` on
  Junos and SR Linux, `show file {path} sha256sum` on NX-OS), its answer read
  and compared with the file's checksum. The transfer is marked Verified, or
  Failed with both checksums when they differ (the file is left on the
  device), or Not verified with the reason (no command, the device's error,
  no checksum to read, a path with characters a device's command line cannot be trusted with, a device that stays silent). A platform's
  `checksum_command` (with `{path}`) and `checksum_algorithm` (`md5` or
  `sha256`) are changeable in `_platforms.yaml`; `verify_uploads: off` turns
  the check off for a host or folder, and a file job's pre-flight says which
  hosts are checked [166].

Changed

- The approval digest of a platform now covers `checksum_command` and
  `checksum_algorithm`, so approvals already given for a changed built-in
  definition are asked once more. A definition from the workspace is not run
  for the check until it is approved [166].
