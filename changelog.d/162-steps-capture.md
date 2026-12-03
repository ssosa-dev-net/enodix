New

- A snippet's steps can keep a value from the device's output with
  `capture`, for `{{name}}` in the lines of later steps, and run a step only
  `if`, or `unless`, a pattern showed in the last output. The preview shows
  both. A kept value may hold only ASCII letters, digits and
  `. _ : / @ + , = -`; anything else (a blank, `|`, `;`, `$`, `?`, a line
  break), a leading `-`, more than 256 characters, or a line it would turn into another
  command that can take a device down stops the run, and nothing more is
  sent [162].
