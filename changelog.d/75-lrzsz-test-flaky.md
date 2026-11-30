For contributors

- The lrzsz interoperability test no longer fails now and then on a loaded
  machine: lrzsz's receiver flushes its terminal as it exits and, on a pseudo
  terminal pair, that threw away the last ACK, so the test waited for an
  answer that was gone. lrzsz now talks to the test through a socket pair,
  and a timeout names the transfer and its last state [75].
