For contributors

- The core can take the password, the key passphrase or the enable secret of
  a credential profile from 1Password, Bitwarden, HashiCorp Vault or `pass`
  when a login needs it: the profile keeps a reference, and the manager's own
  command line client is run with a fixed list of arguments, once for all the
  hosts of a job. `enodix-cli` reads such a login too, through the running app
  or by itself. The app does not offer it yet [177].
