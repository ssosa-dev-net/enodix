Fixed

- Running a snippet with steps from the main window no longer says
  "Cannot run …: the session is no longer connected" after it started, and
  the reason a snippet could not be sent or run (for example that it changed
  since you looked at its steps) is now shown in the Snippets view, where
  you are, instead of only in the Hosts view [73].

For contributors

- The smoke test drives snippet steps through the interface: the question
  with its preview, Cancel, Run to the bar's end, Stop, typing in the
  terminal, and a snippet changed after the preview. A serial file transfer
  and a login through the system ssh are still not driven [73].
