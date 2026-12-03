New

- `enodix-cli run <workspace> <saved job>` and `enodix-cli backup
<workspace>` run a saved job or a config backup without the window, by
  hand or from Task Scheduler, cron or a systemd timer. They take
  `--folder`, `--filter` and `--host`, keep the run and the configurations
  where the app shows them, print a summary (or `--json`) and exit with 1
  when a host failed. Production hosts run only with `--production`, and a
  host whose key the app does not trust fails with the reason. `--plan`
  shows what would be sent and the plan's digest without connecting;
  `--expect-digest` refuses a run whose plan changed since, and lines the
  command guard asks about are sent only with `--confirm-guarded` and
  `--expect-digest` together. Ctrl+C stops a run and its kept run says so
  [159].

Fixed

- Two config backups of the same host saved in the same second, by the app
  and the command line, both keep their version: neither overwrites the
  other [159].
