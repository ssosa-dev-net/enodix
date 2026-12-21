New

- A Python script run as a job can drive a session you have open, once you
  let it: `enodix.session("r1")` asks you with a card naming the job and
  the open sessions, and gets only those you tick, for that run. What it
  types goes through the same checks as a paste (the command guard, the
  production question showing the lines, your paste settings), a line
  with a control character is refused, and the multi-send group never gets
  it. `send`, `read` and `expect` (with a timeout) work on what the session
  shows. A card lists what scripts hold, each with Take back; typing in
  the session takes it back too, and the grant ends with the script. Each
  grant and each text sent is in the session log and the activity record
  [161].
