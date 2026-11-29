For contributors

- The test that closes the app while a file is sent no longer loses a race on
  a loaded machine: the close is issued before the device is let go on, so
  the file cannot finish first. The smoke step that drags a tab into another
  pane waits for the panes to be at rest first [221].
