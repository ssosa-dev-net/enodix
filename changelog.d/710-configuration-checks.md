New

- **Configuration checks**: write rules for what your devices' configurations
  must have and must not have, per platform, and enodix checks the latest
  backup of each host against them. A finding opens the backup at its line, a
  host can be an exception with a reason, and the results can be saved as CSV.
  A finished backup says which hosts started to fail. Nothing connects to a
  device. The rules are yours, in `_checks.yaml` in the workspace; a few
  examples help to start. `enodix-cli check` does the same without the
  window [710].
