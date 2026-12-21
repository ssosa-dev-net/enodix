Security

- The command guard asks about a command with a `?` in it. Cisco IOS shows
  help at a `?` and keeps it out of the line, so a pasted `reload?` and
  Enter ran `reload` with no question, and so did a snippet, a mapped key
  or a script job that sent it. A line is now also read with every `?`
  taken out, on every host, and one that begins with a `?` also without
  the key that ends the device's list of commands (`?qreload`) [446].
- An anti-idle text with a character the host's encoding cannot hold is no
  longer sent, nor asked about: the character reached the device as `?`, so
  such a text could run a guarded command unseen [446].
