Fixed

- A session whose log file was still being created (on a slow network share,
  say) as you renamed or moved its host went on logging under the old name, or
  that file stayed in the old folder. The log now follows its host [618].
- Quitting the app no longer waits a second time for a session log that its
  disk or share had not finished in time when the session closed [618].
