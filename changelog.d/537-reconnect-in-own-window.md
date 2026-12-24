Fixed

- A session of a host with `auto_reconnect: true` reconnects by itself in a
  window of its own too. Before, moving it there turned that off without a
  word. A closed session that moves while it counts down to its next try goes
  on counting in the window it moves to [537].
