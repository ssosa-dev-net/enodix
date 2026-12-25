Fixed

- On Linux a schedule whose time passed while the computer slept ran when it
  woke up, hours late: a change planned for 02:00 could go out at 08:30. A
  run that starts more than 10 minutes late now sends nothing and is listed
  as "not run: too late", also when it had to wait for the schedule's run
  before it. Start the app once after the update, so that
  schedules set before get this too. `enodix-cli run` and `backup` take the
  same rule for your own timers, with `--due` [543].
