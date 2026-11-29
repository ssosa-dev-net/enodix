Security

- The credential agent answers only what the asker may have. A script job
  gets a token of its own and, with it, only the logins of its hosts (and
  their jump hosts) and its workspace's named secrets, while it runs and
  only in its own processes. Any other program, `enodix-cli` or a Nornir
  script run by hand included, gets nothing until you allow it in the
  app's window, which names the program and what the system says started
  it. A yes hands the program a key: a script that uses the Python package
  keeps it in memory and is asked once, `enodix-cli` run by hand asks each
  time. The key can be taken back, ends with the app or after 8 hours, and
  even then gives only the open workspace's logins. The Credentials view lists what was asked lately and by which
  program. Cancelling a job on Linux also ends the processes its script
  started outside its process group. Before, any program running as you
  could ask for any login of any workspace while the app ran [95].
