For contributors

- The serial console of the test suite no longer goes silent under load on
  Windows, where a socket read with a timeout can fail just as a byte
  arrives. It failed the vault lock test of a serial job now and then [255].
