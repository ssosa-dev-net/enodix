Fixed

- A snippet's steps are refused, with nothing sent, when a line or answer holds
  a character the host's encoding cannot hold (it would go out as `?`, the help
  key); the window names the characters by code, as for a paste. Typed input is
  unchanged and the guide says so [224].
