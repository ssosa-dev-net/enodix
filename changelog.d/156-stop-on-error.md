New

- A snippet job now stops a host at the first line its device prints that
  matches the platform's error patterns (`% Invalid input`, `syntax error`,
  `Error:` and the like, built in for the six platforms and changeable as
  `error_patterns` in `_platforms.yaml`): the host fails with that line and
  what was sent, and gets nothing more. Pre-flight says which rule applies to
  each host, and a job can carry on after errors if you tick the option
  (saved jobs keep it) [156].

Changed

- A job that used to finish past an error line now fails that host there:
  tick **Carry on after errors** for snippets where such a line is expected [156].
- The approval digest of a platform now covers its `error_patterns`, so
  approvals already given for a changed built-in definition are asked once
  more [156].
