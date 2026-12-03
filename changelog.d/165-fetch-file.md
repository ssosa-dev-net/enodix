New

- **Fetch file…**, a job that fetches one named file from each host into
  `<folder>/<host>/` on your computer: tech-support bundles, crash files.
  The path may use host variables, the host's name becomes a safe, unique
  folder name, nothing is written through a link, a file already there is
  never replaced (the new one gets a numbered name, unless you choose to
  replace it), and a host without the file fails with the device's message
  while the others go on. The kept run records each file's path, size and
  checksums [165].
