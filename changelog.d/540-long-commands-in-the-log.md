Fixed

- A command longer than the window is wide is in the session log as it was
  typed. In bash, zsh and other shells that wrap the line themselves, its end
  was written over its beginning [540].
- A control sequence with an enormous count no longer ends the session it is
  sent in [540].
