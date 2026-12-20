For contributors

- `enodix_core::schedule` holds when a schedule runs (every day or some
  days of the week at a time, or every N hours from a time of day), when it
  is next due, the systemd `OnCalendar=` and Task Scheduler triggers that
  run it at the same moments, and the headless binary's arguments for a
  scheduled run. A schedule that cannot be used (a week with no days, an
  hour count out of range, a name the binary would not take) gets neither
  scheduler anything, and `enodix-cli`'s `--scheduled` checks a name by
  the same rule. Nothing uses it yet: it waits for where schedules are kept
  [329].
