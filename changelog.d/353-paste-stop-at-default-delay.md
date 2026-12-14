Fixed

- A paste at the default line delay now shows its bar for as long as lines
  wait to go out. Stop, a key typed (Ctrl+C too), disconnecting or closing
  the tab holds back the lines not yet handed to the connection, and the
  count of lines sent is correct. Before, the whole paste was handed over
  at once and nothing could stop it. Lines the connection already took
  (an SSH channel takes up to about 2 MiB) still reach the device and run.
  A stop forgets the paste's approval. A stopped paste to the multi-send
  group stops every member, also those shown in another window. A line
  the app refuses ends the paste with its reason, not as a stop [353].
