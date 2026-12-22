New

- A credential profile can take its password, key passphrase or enable secret
  from your team's secret manager (1Password, Bitwarden, HashiCorp Vault or
  `pass`) when a login needs it. The profile keeps only where the secret is;
  the app runs the manager's own command line client, once for all the hosts
  of a job, says who is being asked, and holds the secret in memory for 30
  seconds, or until the job ends. `enodix-cli` reads such a login too, through
  the running app or by itself. Preferences, **Secret managers** shows the
  program run for each. An earlier version of the app cannot read such a
  profile and, with the vault on, cannot open a vault that holds one. It has
  been tested with a stand-in program, not yet with the managers' real
  clients [177].
