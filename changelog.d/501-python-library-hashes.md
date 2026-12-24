Security

- The app's Python setup installs a library only if its file is the one the
  app was tested with: every version it can install is listed with its
  SHA-256, and anything else under that version, from a changed mirror for
  example, is refused. Setting up an environment again downloads the ticked
  libraries again (or takes them from pip's cache), to check them [501].
- No package is built from source on your computer any more: the app ships a
  ready-made package of pyeapi, which NAPALM needs and which is published as
  source only [501].

For contributors

- The weekly dependency check covers the Python libraries of
  `python/constraints.txt`. It also covers Svelte, which is built into the
  app, in its own right: until now it did only because another package needs
  it [501].
- `npm run python:pins` writes the versions with their hashes, and
  `npm run test:python` installs every library of the list as the app
  does [501].
