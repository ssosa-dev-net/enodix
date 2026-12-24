Fixed

- The list of schedules shows the whole outcome of a schedule's last run. It
  said "3 done" when 497 other hosts had been left out, and nothing when the
  git store had failed: it now counts the hosts left out, as a warning unless
  the schedule allows them, and says that the git store failed. A config
  backup's run keeps what the git store did with it, and its tab shows it
  [532].
- A schedule whose saved job was renamed or deleted in the workspace is
  listed as not run, saying so. Until now the list went on showing its last
  good run. `enodix-cli run --scheduled` keeps such a run and exits with 5,
  not 1; in its JSON the `step` has the new kind `goneJob` [532].
- The review of a schedule leaves out a host whose key passphrase was typed
  in the app and not saved in its credential profile, and says to save it
  there. The schedule's run cannot know that passphrase, so its plan never
  matched the one reviewed, however often it was reviewed again [532].
