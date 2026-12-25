Fixed

- A pasted line of only `#`, `$` or `>` no longer stops a paste that waits for
  the prompt, on a device whose prompt ends in that character, and no longer
  ends a snippet's steps with a timeout [614].
