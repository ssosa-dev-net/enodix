Fixed

- Renaming or moving a host, or a folder above it, no longer strands its file
  transfers. Those waiting stayed under the old name and never started after
  a reconnect, one that had stopped could not be resumed, and a Files tab in
  a session window stayed on the old name. Every Files tab and transfer of
  the host now follows it [463].
- A host given the name of one you deleted no longer takes over the transfers
  still waiting in the deleted host's Files tab: that tab closes, in
  whichever window it is, and they are cancelled. Text edited in it and not
  saved is lost without a question [463].
- A session window that closed because you switched workspace with only Files
  tabs in it is no longer offered in the session menu as a window to open a
  session in, where choosing it failed [463].
