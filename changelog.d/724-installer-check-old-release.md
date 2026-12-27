For contributors

- The installer check in Windows Sandbox works with an older release from 0.9.0
  on: such a release already keeps its data under the current name, and the
  check now compares the files it put there before and after the update, instead
  of reporting a move that never had to happen [724].
