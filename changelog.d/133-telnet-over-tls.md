New

- Telnet over TLS, as console servers offer it: turn on **Telnet over TLS**
  (`telnet_tls: true`) for a telnet host or folder; the port is 992 unless
  set. Only TLS 1.2 and 1.3 are used, and the device's certificate must be
  for its address and signed by an authority this computer trusts, or by
  the ones in the host's **TLS CA file** (`tls_ca_file`), which you approve
  on this computer before its first use and again when it changes. A self-signed
  certificate is shown with its SHA-256 fingerprint for you to trust once or
  remember, as a host key is; a remembered certificate that changes is
  refused, and there is no switch to ignore certificate errors. It works
  through SSH jump hosts too [133].
