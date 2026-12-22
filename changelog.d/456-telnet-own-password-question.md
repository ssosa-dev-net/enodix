Security

- On a telnet host with local echo and login answers from the profile, what
  you type at a password or privilege question of its platform's own (such
  as `PIN:`) is no longer shown nor written to the session log, also when
  the device asks it on the line of its prompt or of a refusal, and when you
  have not approved the platform's definition on this computer. Only
  questions with the usual words, such as `Password:`, were hidden [456].

Fixed

- A platform's own login question with a letter outside ASCII, such as
  `Contraseña:`, is answered from the profile on a telnet or serial host
  whose encoding is not UTF-8 too, and what you type at it under local echo
  is hidden [456].
