Security

- A snippet's steps no longer send a line holding a control character
  (Ctrl-U, a backspace, DEL, Escape, a tab, an invisible character), from
  the steps themselves or from a value filled in: the device would act on
  it and run another line than the one previewed, which the guard against
  commands that take a device down could not see. Such steps cannot be
  saved, and a host whose value holds one is left out of the run, in the
  app, in a job and in `enodix-cli run`; the message names the variable and
  the character [342].

Fixed

- A step whose line ends like a prompt (`show run | include 100%`) no longer
  takes its own echo for the prompt, sending the next line before the device
  answered [342].
