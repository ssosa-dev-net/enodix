Fixed

- With a Files tab on the same host in two windows, closing one of them could
  cut the other window's transfers ("connection lost") and leave its queued
  ones waiting until something new was added. Now a transfer keeps the
  connection it runs on until it ends, the queued ones go on over the tab
  left open, and the closed tab's connection ends once nothing uses it. A
  transfer running when its own tab reconnects also carries on to the end
  [348].
