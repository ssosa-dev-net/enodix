Fixed

- Setting up the app's Python environment installs every library, and
  everything it needs, at versions known to work, and from ready-made
  packages only: a library released without them for your Python (as
  lxml 6.2.1 was today, which NAPALM needs) no longer makes the setup
  try to compile it and fail. The Python bridge's tests use the same
  versions [98].
