Security

- The app's core now checks every pasted line against the paste it planned:
  a pasted line is sent only as planned, to the session it was planned for,
  after the yes the window passes on when the paste asks, and not after the
  session reconnects or its host is marked production. The core plans with
  its own record of the host's environment and, for a multi-send group, of
  the group's members, whatever the window says; a group paste's lines stop
  when the group changes. A paste the host's encoding cannot hold is
  refused by the core too, and one with a character that becomes a control
  byte in that encoding asks; the encoding is the one the open session
  sends in, even after its host's encoding is edited. A refused paste is said in the terminal. This
  guards against a fault in the window, not against a window that has been
  taken over, which shows the question itself and could type a paste a
  line at a time [116].
