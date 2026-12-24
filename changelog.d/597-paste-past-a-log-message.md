Fixed

- A paste that waits for the prompt no longer stops when a console's log
  message hides it. IOS shows one at every `end` and, without
  `logging synchronous`, not the prompt again, so the lines after it, such as
  `write memory`, were never sent. The paste now presses Enter once, after 3
  quiet seconds, to see the prompt again, as a snippet's steps do [597].
