Fixed

- A log message that a console shows after its prompt no longer stops a job.
  IOS shows one at every `end` and, without `logging synchronous`, not the
  prompt again: the job waited until its time was over, failed, and never sent
  the lines after it, such as `write memory`. It now presses Enter once, after
  3 quiet seconds, to see the prompt again. So do a snippet's steps, and a job
  before it logs out of a serial console [513].
- Log messages after the prompt, and the prompt itself, are no longer kept in
  a config backup [513].
