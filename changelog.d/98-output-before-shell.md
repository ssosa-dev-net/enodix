Security

- An SSH device that prints more than 8 MiB before confirming the shell is
  now refused ("the device printed more than 8 MiB before confirming the
  shell"). Before, everything it printed was kept in memory until it
  confirmed the shell or the connect timeout ran out [98].
