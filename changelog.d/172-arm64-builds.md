New

- Releases now come for ARM64 too: an installer and a portable zip for
  Windows on ARM, and a .deb, an .rpm and an AppImage for Linux on ARM64.
  Installed copies on Windows on ARM update themselves like the x64 ones
  [172].

For contributors

- CI runs every check on GitHub's ARM64 runners as well (`windows-11-arm`,
  `ubuntu-24.04-arm`), and `npm run release` builds for the architecture
  of the computer it runs on [172].

Changed

- The Python environment the app sets up pins `cryptography` 51.0.1
  (was 50.0.2), the first version since 46 with wheels for Windows on ARM,
  so the setup works there too, with Python 3.12 or newer (PyYAML has no
  builds for older ones there): from an older Windows ARM64 Python the setup
  now says what it needs before it installs anything, instead of failing in
  pip [172] [501].
