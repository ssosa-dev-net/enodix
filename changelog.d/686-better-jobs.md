New

- A file send or a file fetch can be saved as a job, run again with one click,
  put on a schedule and run with `enodix-cli run`. Such a job names files on
  your computer, and the workspace may come from somebody else, so the app
  shows what it would do and asks before it runs one here for the first time,
  and again when the job changes. Your yes is listed in Preferences under
  Approvals [686].
- Before a job sends a file, the app asks every device how much room it has,
  and nothing is sent until all have answered. When the file does not fit on a
  device, or a device does not say, you decide what to do. Where SFTP does not
  say it, the app runs `dir` on Cisco IOS and NX-OS; a platform definition can
  name another command with `free_space_command` [686].

Changed

- A snippet with steps answers a pager (`--More--`) with a space, in a terminal
  and in a job, instead of waiting until the step's time runs out. A space is
  sent only for a line that is the pager alone, never at the device's prompt
  [686].
- A file job, also one that runs with nobody watching, sends nothing to a
  device that says the file does not fit [686].
