Fixed

- One value that cannot be used in a `_folder.yaml` (`keepalive: 30s`) no
  longer takes the file's other settings away from the hosts below: they keep
  their production mark, jump host and credential profile, and the problem
  names the value. Where the `environment` itself or the whole file cannot be
  read, such as after a git merge that left its marks, those hosts count as
  production until it is put right. A job's pre-flight list names the file and
  the hosts below it, and a `_folder.yml`, which is never read, is listed as a
  problem. The line at the foot of the Hosts view counts problems, no longer
  "files that could not be loaded" [514].
