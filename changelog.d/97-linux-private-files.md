Security

- On Linux the data folder is yours alone (0700) from the first start, and
  session logs, job results, config versions and the known host keys are
  created readable by you alone (0600), whatever your umask. The first start
  after the upgrade tightens what an older version wrote with the system's
  default permissions, once, and never follows a link [97].
