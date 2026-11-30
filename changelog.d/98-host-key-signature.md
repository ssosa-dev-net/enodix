Security

- A device whose host key signature is not valid for the key exchange, or
  not of the algorithm agreed in it, is now refused with a message that says
  so, and that this can mean someone in the middle of the connection,
  instead of "could not open the session: Wrong server signature". An old
  device that offers SHA-2 and signs with SHA-1 is refused the same way,
  with Legacy crypto on or off, as OpenSSH refuses it; the Legacy crypto
  page now says so [98].
