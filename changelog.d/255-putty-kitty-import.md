Fixed

- The PuTTY import reads the registry through its Unicode functions, so a
  host name or username with letters outside English comes out as written;
  the console's code page of `reg query` turned them into other letters or
  `?` before [255].
- The PuTTY import reads a folder of session files up to 64 MiB and 200,000
  entries in all, and refuses a wrong folder (a home, a drive) at once
  instead of reading every file in it [255].

New

- The PuTTY and KiTTY import reads KiTTY's own registry key (KiTTY when it
  is not portable), from the registry and from a `.reg` export of it [255].
- The PuTTY and KiTTY import makes an SSH proxy that forwards the connection
  the host's jump host when the proxy is another SSH session of the import,
  by name or by host and port [255].
