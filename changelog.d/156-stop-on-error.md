New

- A snippet job now stops a host at the first line its device prints that
  matches the platform's error patterns (`% Invalid input`, `syntax error`,
  `Error:` and the like, built in for the six platforms and changeable as
  `error_patterns` in `_platforms.yaml`): the host fails with that line and
  what was sent, and gets nothing more. Pre-flight says which rule applies to
  each host, and a job can carry on after errors if you tick the option
  (saved jobs keep it) [156].
