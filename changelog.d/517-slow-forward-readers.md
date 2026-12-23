Fixed

- A port forward, or a tunnel for a Python script, no longer cuts off a
  program as soon as it is 8 MiB behind the device, which could leave a
  download short that looked complete. Up to 256 MiB now wait for a program
  that reads slowly. One that falls further behind, or stops reading while
  much waits, loses its connection with a reset, never an ordinary end. When
  the far side ends only its sending half, it still gets what the program
  sends [517].
