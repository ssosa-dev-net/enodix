New

- The config history can keep fewer versions: "Keep backup versions" and "Keep
  backup versions (days)" in a host or folder settings delete older versions
  after each backup, never the newest; by default everything is kept [163].

Fixed

- Config history versions are named by UTC time, so the hour that repeats when
  clocks go back no longer makes the wrong version the latest or compares a
  backup with the wrong one; versions kept before are still read and ordered,
  and times show in local time as before [163].
