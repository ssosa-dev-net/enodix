Fixed

- On a host with no platform, snippet steps and a paste that waits for the
  prompt no longer take a copy's progress for the prompt: a line that pauses
  at a figure such as `Copying... 50%` or at a bar of `#` is waited out, and
  the next line goes once the device's prompt is back [162].
