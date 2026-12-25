Fixed

- A login that the unlock moved from the system's keychain into an older vault
  file is no longer lost when the newer file comes back. The keychain keeps it
  until you use the older file as it is or save a change to the vault, or until
  the newer file is back and has the login too [609].
