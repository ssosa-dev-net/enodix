Fixed

- Telnet over TLS: a certificate with an RSA key under 2048 bits is refused
  with the reason, without first asking whether to trust it. A device with
  only old TLS settings, and every other refusal, is now explained in plain
  words with what to do next [498].
