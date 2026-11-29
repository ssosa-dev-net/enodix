Fixed

- Keys typed while a session was opening, or quickly one after another,
  could reach the device out of order (`lines` arriving as `l0i0n0es`): each
  key was its own request to the app, handled in no set order. A session's
  input now goes one request at a time, in the order it was made, whatever
  its origin. A session is not moved to another window or docked while its
  input is still being sent, and a reconnect never sends the old
  connection's queued input to the new one [220].
