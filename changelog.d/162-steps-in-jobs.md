New

- A job can run a snippet with steps: each host runs the steps with its own
  values and the values it keeps, after the job has logged in and turned
  paging off. Pre-flight shows each host's steps, names a step's line that
  can take a device down, and confirms production hosts as for any job;
  steps changed after you looked are refused at the start. A stop pattern, a
  platform error line, a wait that runs out (a question nothing answers) or
  a kept value that does not show fails that host at that step, and the
  other hosts carry on. `enodix-cli run` runs such a saved job the same way
  [162].
