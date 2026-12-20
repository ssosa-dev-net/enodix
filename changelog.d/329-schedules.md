New

- Schedules: a saved job or a config backup can run by itself, every day
  or on some days at a time, or every few hours. Set one in the Jobs view
  after seeing its plan; each run runs only that plan, and once the job
  or its hosts change it runs nothing and asks for a new review. The app
  registers it with Task Scheduler on Windows (as you, while you are
  logged on, with no window) or as a systemd user timer on Linux, lists
  when it is next due and how its last run went, removes it with its
  saved job, and checks the registered tasks when it starts. Schedules
  are kept on this computer, never in the workspace, and each runs the
  folder it was set in: another copy of the workspace lists it without
  changing it. Uninstalling on Windows removes your tasks (an upgrade
  keeps them); on Linux, run
  `enodix-cli unregister-schedules --yes` before removing the package.
  The portable copy, the AppImage and macOS cannot set schedules [329].
