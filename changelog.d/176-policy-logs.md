New

- An administrator can require session logs for everybody who uses a computer,
  with `session_logs: required` in the policy. Every session to a device is
  then logged, whatever a workspace says. One whose log cannot be written does
  not start, and a job that cannot be recorded beside the logs sends
  nothing [176].
- `log_folder` and `log_syslog` in the policy say where session logs go: a
  folder, in which each user has one of their own, and a syslog server that
  gets them as they are written. Preferences shows both, locked [176].
