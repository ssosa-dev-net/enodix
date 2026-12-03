New

- "Record…" in a session's menu records what you type and the prompts the
  device shows, and Stop opens them as a new snippet with steps, unsaved,
  in the steps editor. Each line is a step that waits for the prompt seen
  after it; answers to questions such as `[confirm]` are kept as answers.
  Passwords are never recorded: what you type at a password question, or
  without echo, becomes a variable such as `{{password}}`, and a value
  after `secret`, `password`, `community`, `key` and the like inside a
  line becomes `{{secret}}`, listed in the draft [162].
