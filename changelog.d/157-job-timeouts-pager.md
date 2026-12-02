New

- A job can set its own **quiet time** (how long a host may stay silent
  without its prompt, 60 s unless set), **longest command** (30 minutes
  unless set) and **hosts at once**, saved with the job
  (`quiet_timeout`, `command_timeout` and `parallel` in `_jobs.yaml`). A
  platform definition can set its own defaults (`quiet_timeout`,
  `command_timeout` in `_platforms.yaml`); the job's setting wins over the
  platform's, which wins over the app's, and pre-flight says which applies
  to each host [157].
- A job answers a pager (`--More--`, `---(more 34%)---`, `<--- More --->`
  and the like) with a space and keeps nothing of it in the output. The
  pattern is the platform's `pager_pattern`, built in for the six platforms
  and changeable in `_platforms.yaml` (blank turns it off) [157].

Changed

- The approval digest of a platform now covers `pager_pattern`,
  `quiet_timeout` and `command_timeout`, so approvals already given for a
  changed built-in definition are asked once more [157].
