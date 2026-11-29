Fixed

- With Legacy crypto on, a device whose Diffie-Hellman group exchange has
  only 2048-bit groups is reached: the session now takes groups from 2048
  bits, and asks for 3072 instead of 8192, which an old processor could
  take longer to answer than the connect timeout [83].
- A group exchange whose group the session refuses now says so: the
  message names the size the device sent and whether Legacy crypto would
  help. For a group smaller than 2048 bits, which is refused even with the
  switch on, it offers the system's ssh client. Before, it ended with "Key
  exchange init failed" [83].
