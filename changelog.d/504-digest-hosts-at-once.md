Changed

- `enodix-cli run` and `backup`: the plan's digest now also covers how many
  hosts run at once (a saved job's `parallel`), the terminal type, the
  platform's prompt and privilege question, the pause between a snippet's
  steps, and the secret patterns and guarded commands a workspace adds to a
  platform. Before, a job reviewed for one host at a time could be changed to
  50 and still run on its old digest. **Every digest taken before no longer
  matches**: run the same command with `--plan` and give the new digest to
  each scheduled run [504].
- `--plan` says how many hosts run at a time (`parallel` with `--json`), and
  so does the review of a schedule in the app [504].
