Security

- A stored password no longer follows whatever address the workspace gives
  its host. The app remembers, on this computer, the address and port each
  host's credential profile last logged in at; a stored password (a jump
  host's too, or the enable secret a job types) waits for your yes in the
  pane before it goes to a new address ("r1 was 10.0.0.1 and is now
  203.0.113.9"). A key or agent login goes on, and the host-key card says
  where the host was. The automatic reconnect stops when the address
  changed while it waited, a job skips such a host with the reason, and
  `enodix-cli` hands out no such password. A reconnect by hand with a
  typed password asks the same before it goes to a new address. A
  workspace id opened from a folder other than the one first seen asks, in
  a card, before it may use the profiles and named secrets stored under it
  [93].
