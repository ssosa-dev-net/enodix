Fixed

- A slow disk or network share no longer holds a terminal back: session
  logs are written on a thread of their own. If the log falls far behind,
  the session shows "Not logging" and goes on [155].
