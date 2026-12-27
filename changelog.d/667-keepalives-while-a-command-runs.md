Changed

- An SSH connection whose device answers nothing is given up after 3 minutes,
  instead of 45 seconds with the default timeout: IOS-XE answers no keepalive
  while a slow command such as `show tech-support` runs, and its session, or
  the script behind it, was cut. The setting **Keepalives that may go
  unanswered** still decides where it is set [667].
