Fixed

- A session whose log file was still being created (a slow network share, say)
  as you renamed or moved its host went on logging under the old name, or left
  that one file there. The log now follows its host [618].
- Quitting the app no longer waits again for a session log whose disk or share
  had already not answered in time when the session closed [618].
