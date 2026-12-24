Fixed

- The config history keeps no new version for lines that change by
  themselves: on `ios` the load and time that `exec prompt timestamp` adds
  and the comment that changes after a reload, on `junos` the role above the
  prompt (`{primary:node0}`) that changes when a cluster fails over. If your
  workspace sets its own **Ignored lines** for `ios` or `junos`, add these
  there yourself. If it changes anything else of `ios` or `junos`, the app asks
  you to approve that definition once more [529].
