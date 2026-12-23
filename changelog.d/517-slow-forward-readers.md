Fixed

- A port forward, or a tunnel for a Python script, no longer cuts off a
  program that reads more slowly than the device sends, which could leave a
  download short that looked complete. A program that stops reading still
  loses its connection, now with a reset instead of an ordinary end. When
  the far side ends only its sending half, it still gets what the program
  sends [517].
