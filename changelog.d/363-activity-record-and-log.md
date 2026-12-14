Fixed

- The operator a session log, a job run and the day's activity name is the
  account the app runs as, asked of the system (`DOMAIN\user` on Windows),
  not what the `USERNAME` or `USER` environment variables say; a name taken
  from the environment because the system did not give one is marked so.
  The guide says what these records are: attribution, not evidence [363].
- A session log that gave up (a disk too slow to keep up, a failed write, or
  not finished writing when the session closed) now ends with a line saying
  when and why, and how much waiting output was dropped, instead of looking
  like a log that ended; one not finished when its session closed is listed
  under Today in the Jobs view [363].
- The lines the app writes into a session log (a confirmed paste, a
  snippet's steps, a log that gave up) start with `§`, and a device's line
  that starts with `§` gets a space in front in the text log, so a device
  can no longer print a line that passes for the app's [363].
