Changed

- The command guard asks about shorter forms of each platform's
  destructive commands, as each vendor documents its abbreviations: on IOS
  `er st` and `erase` with anything after it, `fo flash:` and `fa`; on
  Junos `req sy reb`, `req sy h` and `lo fa`; on EOS `z c`; on NX-OS
  `format`. On a host with no platform, `format` still counts from
  `form`, so a shell's `for` loop is not asked about. The forms have not
  yet been tried on a device [354].
