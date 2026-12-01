For contributors

- The Windows Sandbox smoke run gets the host's OpenSSH client (mapped read-only, on the PATH), so the system ssh steps pass there; with no ssh client at all the smoke test skips those steps and says so [260].
