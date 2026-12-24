Fixed

- Saving in the app keeps the comments, blank lines, quotes, lists on one line
  and line ends of a workspace file: only the lines of what you edited change.
  Before, a save wrote the whole file anew without them, though the guide
  promised that comments stay. If a comment would still go (you clear a field
  that has one on its line, say), the app names it and asks before it saves
  anything [533].
- Putting the answers of a snippet in another order, and nothing else, is saved.
  The first answer that fits is given, so the order matters [533].
