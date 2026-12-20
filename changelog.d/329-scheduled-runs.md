New

- `enodix-cli run` and `backup` take `--scheduled <name>` for a run a
  scheduler starts. It needs `--expect-digest`, never asks anyone (the
  logins come from the keychain only, never from the running app or the
  vault), and the kept run names its schedule. When the logins are in the
  vault, or the plan is not the one reviewed, nothing runs: the app's runs
  list it as a run that did not run, saying why, and the exit status is 5.
  This adds exit status 5 to the command line's contract; the Python
  package names it `EXIT_NOT_RUN` [329].
