Security

- **The system ssh tab checks the host key against the app's list.** The tab
  that runs the computer's own `ssh` for devices that need outdated algorithms
  is given only the keys the app trusts for the host, with strict checking, so
  a changed or revoked key is refused there too. A host the app has no key for
  shows its key on the usual card first, and the client connects only after
  you trust it. The client no longer reads your `~/.ssh/config`; it is given
  the credential profile's key file, if it has one [129].
