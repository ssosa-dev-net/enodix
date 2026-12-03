New

- Telnet and serial sessions can enter privileged mode after a login they
  answered: turn on **Enter enable mode (telnet, serial)** (`enter_enable`)
  on a host or folder, next to **Answer the login**. At the device's first
  user-mode prompt the session sends the platform's privilege command
  (`enable` on `ios` and `eos`) and answers its password question with
  the credential profile's enable secret, once (only with an enable secret stored), only as the whole last
  line right after that command, and never once you type. The secret is
  never shown or logged, does not follow a changed address or serial port
  without your yes, and the header says **Login and enable answered**
  [131].
