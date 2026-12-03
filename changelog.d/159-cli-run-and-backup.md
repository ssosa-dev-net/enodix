New

- `enodix-cli run <workspace> <saved job>` and `enodix-cli backup
<workspace>` run a saved job or a config backup without the window, by
  hand or from Task Scheduler, cron or a systemd timer. They take
  `--folder`, `--filter` and `--host`, keep the run and the configurations
  where the app shows them, print a summary (or `--json`) and exit with 1
  when a host failed. Production hosts run only with `--production`, lines
  the command guard asks about only with `--confirm-guarded`, and a host
  whose key the app does not trust fails with the reason [159].
