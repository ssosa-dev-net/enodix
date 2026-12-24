New

- An administrator can decide some settings for everybody who uses a computer,
  with one small file that only an administrator can write:
  `C:\Program Files\enodix policy\policy.yaml` on Windows,
  `/etc/enodix/policy.yaml` on Linux. `legacy_crypto: forbidden` keeps every
  SSH connection to modern algorithms, whatever a workspace says, and closes
  the tab with the system's ssh. `update_check: forbidden` stops the app from
  looking for and installing newer versions; `required` makes it look at each
  start. The window locks what the policy decides and lists it in Preferences
  under **Set by your organisation**. A mistake in the file closes nothing
  else, and a notice stays until it is put right. The policy guides the
  installed program; it does not stop a user who runs another one. Without a
  file nothing changes [176].
- `enodix-cli policy` shows the policy of the computer (`--json` for
  inventory tools), and `enodix-cli policy check <file>` checks a file before
  you roll it out [176].
