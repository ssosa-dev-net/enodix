Security

- `enodix-cli run` and `backup`: the plan's digest now also covers how each
  host is reached and logged in to: the telnet port, telnet over TLS or in
  the clear (and its certificate authorities), the serial line's settings,
  every jump host's address, port and login, the proxy or proxy command,
  the kind of login, legacy algorithms, agent forwarding and the timeouts.
  A teammate who turns TLS off or moves a host's port no longer gets past
  `--expect-digest`. Every digest taken before no longer matches: run the
  same command with `--plan` and give the new digest to each scheduled run
  [362].

Changed

- `enodix-cli run` and `backup` no longer exit with 0 when hosts were left
  out: they exit with 3 when every host that ran finished but others were
  skipped (`--allow-skipped` makes that 0), and with 4 when the run could
  not be kept whole with the app's runs. The `--json` summary gains
  `unkept`. This changes the command line's contract: a scheduler that
  treated only 0 as success now sees partial runs. The Python package
  names the statuses (`CliFailed.kind`, `enodix.EXIT_SKIPPED`,
  `EXIT_NOT_KEPT`) [362].
