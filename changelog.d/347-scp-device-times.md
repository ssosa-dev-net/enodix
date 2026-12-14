Fixed

- Over SCP with file times on, a device sending a time this computer cannot
  hold no longer stops every later transfer to that host until the app
  restarts: the file comes without its time and the row says why. A
  transfer that fails on a fault now always lets the host's next one run,
  and a device that sends endless or repeated header lines fails that one
  transfer instead of using memory without end [347].
