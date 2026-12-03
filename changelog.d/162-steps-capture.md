New

- A snippet's steps can keep a value from the device's output with
  `capture`, for `{{name}}` in the lines of later steps, and run a step only
  `if`, or `unless`, a pattern showed in the last output. The preview shows
  both. A kept value with a line break, a control character, a character
  the host's encoding cannot hold, or more than 256 characters stops the
  run, as does one that would turn a line into a command that can take a
  device down; nothing more is sent [162].
