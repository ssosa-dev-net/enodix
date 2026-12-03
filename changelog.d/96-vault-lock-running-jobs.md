Security

- Locking the vault now reaches a job that is running: the hosts it has
  connected to finish, and the hosts still waiting their turn lose their
  logins (passwords, key passphrases, enable secrets, telnet and serial
  login answers), wiped from memory, and fail without connecting, saying the
  vault was locked. A job's record also no longer keeps the login answers of
  its telnet and serial hosts [96].
