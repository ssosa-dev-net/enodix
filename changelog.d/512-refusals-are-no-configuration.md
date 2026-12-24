Fixed

- A config backup no longer keeps a device's refusal as its configuration.
  When the answer begins or ends with a line the platform's error patterns
  match (`Command authorization failed.`, `% Permission denied for the role`,
  `error: permission denied`), also under the lines `exec prompt timestamp`
  adds, the host fails with the device's words and its versions stay as they
  are. Before, the backup was reported as done and the refusal became the
  newest version, in the git store too [512].
- A config backup that stops before the end of the configuration fails
  instead of being kept: `ios`, `eos` and `frr` configurations must end with
  `end`, and `nxos` ones have at least 6 lines. A platform definition can say
  so for your own platforms with `config_end` and `config_min_lines`. If your
  workspace changes the show-config command of `ios`, `eos`, `frr` or `nxos`
  to one that prints something else, clear them there [512].
- A snippet job stops at the first line when the login may not run it
  (`Command authorization failed.`, `% Authorization failed.`,
  `% Permission denied for the role`, `Error: AAA authorization failed`).
  Before, the host ended as done with nothing changed [512].

Changed

- A config backup that keeps a version with less than half the lines of the
  one before says so in the job, in the run and in `enodix-cli` [512].
- A workspace that changes the built-in `ios`, `eos`, `frr` or `nxos`
  definition is asked to approve it once more, and a scheduled snippet on
  `ios`, `eos` or `nxos` hosts to have its new digest reviewed, because these
  definitions gained patterns [512].
