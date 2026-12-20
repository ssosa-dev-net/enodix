Changed

- A scheduled run (`enodix-cli run` or `backup` with `--scheduled`) that
  cannot be planned or started is now kept with the app's runs as a run
  that did not run, saying why, and exits with 5: a saved job whose folder,
  snippet or filter is gone, a limit naming a folder, filter or host that is
  gone, no host that can run (the reason lists the hosts left out), a
  variable with no value, or a saved job that now runs a Python script.
  A saved job that is gone itself, or a run that cannot be written, is
  still exit 1 with nothing kept [329].
- The name `--scheduled` takes loses the blanks at its ends, and a name of
  only blanks is refused (exit 2): the rule the app's schedules follow
  [329].

Fixed

- A scheduled run whose keychain is there but cannot read the logins (a
  keychain locked because nobody is logged in) now says so, naming the
  hosts and the keychain's error, instead of only asking for the plan to
  be reviewed again; once the logins can be read, the plan may still need
  reviewing if the job was changed too [329].
