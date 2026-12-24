Fixed

- **Keep backup versions (days)** no longer deletes the configuration that was
  in force until a change. A version's days now count from when a newer one
  replaced it, not from when it was saved, and the version just before the
  newest is never deleted for its age [530].
