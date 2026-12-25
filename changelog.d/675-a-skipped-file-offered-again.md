Fixed

- A ZMODEM receive that skips a file no longer counts it twice, and no longer
  fails on the next one, when the device offers the skipped file a second time.
  It does so when two messages cross on the line [675].
