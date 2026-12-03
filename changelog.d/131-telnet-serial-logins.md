New

- Telnet and serial sessions can answer the device's own login questions
  from the host's credential profile: turn on **Answer the login (telnet,
  serial)** (`answer_login`) on a host or folder. The username and the
  password are each answered once, only while the device's first output
  asks them as a whole line (a banner sentence with `Password:` in it is
  no question), the password only right after the username (a console
  left at `enable` gets nothing), never after its prompt, once you type, or after 30
  seconds; a question asked again is left to you. The password is never
  shown or logged, does not follow a changed address or serial port
  without your yes, and the header says **Login answered**. Platform
  definitions can give the questions (`username_prompt`,
  `password_prompt`) [131].
