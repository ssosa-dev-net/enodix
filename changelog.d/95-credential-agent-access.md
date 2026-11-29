Security

- The credential agent answers only what the asker may have. A script job
  gets a token of its own and, with it, only the logins of its hosts (and
  their jump hosts) and its workspace's named secrets, while it runs and
  only in its own processes. Any other program, `enodix-cli` or a Nornir
  script run by hand included, gets nothing until you allow it in the
  app's window, which names the program; the answer holds for that program
  until the app closes, and even then it gets only the open workspace's
  logins. The Credentials view lists what was asked lately and by which
  program. Cancelling a job on Linux also ends the processes its script
  started outside its process group. Before, any program running as you
  could ask for any login of any workspace while the app ran [95].
