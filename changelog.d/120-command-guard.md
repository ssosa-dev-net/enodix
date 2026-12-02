New

- A paste, a snippet, a snippet's steps or a command window line that runs
  a command able to take a device down (`reload`, `write erase`,
  `request system reboot`, `no router bgp` and their short forms, also after
  `do` or `run`)
  asks first, and the question names the line. On a production host it
  always asks; elsewhere a preference decides, on by default. Each built-in
  platform has its own list, a short list applies to every host, and a
  workspace can add commands to a platform with `guarded_commands` but
  cannot remove the app's. A job's pre-flight lists such lines and waits
  for a yes before it starts [120].
