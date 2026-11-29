Security

- The path of an SCP transfer can no longer run a command on the device. A
  path made of letters, digits and `. _ : / -` (`flash:image.bin`) is sent
  as it is; one that also holds a space or
  ``# $ ( ) * + , ; = ? @ [ ] ` { } ~`` goes in single quotes; any other
  character (`'`, `\`, `!`, `" & | < > ^ %`, a line break, anything outside
  ASCII) or a leading `-` is refused before connecting, with the character
  named. The command lines were run under `sh`, `bash`, PowerShell and
  `cmd.exe`; zsh, fish and csh were checked against their documented
  quoting only. This covers a typed path, a platform's file folder and a
  file job's destination filled from host fields, which a shared workspace
  sets. IOS-XE takes a quoted name with a space. SFTP is unchanged and takes
  any name [91].
