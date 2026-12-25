New

- A job run names the saved job it was started from, in the list of past runs
  and in its tab [602].

Fixed

- Deleting old job runs keeps the newest run of each saved job also when two
  saved jobs send the same to the same devices. Until now the app could not
  tell their runs apart. Runs kept before this version are matched as
  before [602].
- A run that a schedule or `enodix-cli` makes appears in the Jobs view while
  it is open, and so does its end. Until now the view had to be closed and
  opened again [602].
- The list of past runs says when a config backup's git store was not
  updated. Only the run's tab said it [602].
- A job no longer fails to start, or a scheduled run to be kept, in the rare
  case that the app or `enodix-cli` looks at the list of runs at that very
  moment [602].
