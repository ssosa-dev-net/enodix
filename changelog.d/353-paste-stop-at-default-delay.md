Fixed

- A paste at the default line delay now shows its bar for as long as lines
  wait to go out, and Stop, a key typed (Ctrl+C too) or disconnecting stops
  what is not sent yet, with a correct count of the lines sent. Before, the
  whole paste was handed over at once and nothing could stop it. A stop
  forgets the paste's approval, and a stopped paste to the multi-send group
  stops every member, also those shown in another window [353].
