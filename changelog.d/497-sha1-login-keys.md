Security

- A login that an RSA key could sign only with SHA-1, because the device does
  not say that it accepts SHA-2, now shows a warning in the session and in the
  **Legacy crypto** marker, with the switch off too. Every such login still
  works in this release. **A coming release will refuse it** unless Legacy
  crypto is on for that host or jump host, and always where your organisation's
  policy forbids outdated algorithms. To be ready, use an Ed25519 or ECDSA
  login key, or turn on Legacy crypto for the hosts the warning names. Jobs,
  their kept runs, `enodix-cli run` and `backup`, and the tunnels of scripts
  name them too [497].
