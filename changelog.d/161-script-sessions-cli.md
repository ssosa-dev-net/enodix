For contributors

- The headless binary has `session list`, `ask`, `send`, `read` and
  `expect` for a script job to drive the sessions the user grants it, with
  JSON answers (`"format": 1`) and exit status 6 for an `expect` that timed
  out; the app does not offer the grant question yet [161].
