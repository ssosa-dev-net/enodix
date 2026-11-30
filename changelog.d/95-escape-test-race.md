For contributors

- The credential agent escape test that replaces the `enodix-cli` file
  after a yes given by hand no longer fails on Windows with os error 32: it
  waits until the script's run of the binary has ended before it copies
  over that file [95].
