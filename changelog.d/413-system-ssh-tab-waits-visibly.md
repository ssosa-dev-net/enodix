Fixed

- Opening a system ssh tab no longer shows nothing while ssh is slow to say
  which algorithms it supports: the tab opens at once and its status line
  reads "Connecting: asking ssh which algorithms it supports…" until the
  answer comes. Closing the tab meanwhile ends the questions and starts no
  ssh [413].
