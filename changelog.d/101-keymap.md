New

- Preferences has a keymap: any key with Ctrl or Alt, or a function key on its
  own, can type text (with escapes such as `\r`, `\e`, `\xNN` and `^C` style),
  send a snippet or Break, or run one of the app's actions. Your keymap is
  yours alone, wins over the app's default keys, and an entry that clashes with
  a key the app keeps or a binding you set is kept and marked "Not in force"
  with the reason. A mapped command (one line, with its Enter) is typed input,
  so it reaches the multi-send group like the keys do; a text of several lines
  is pasted, through the paste checks (a production host and a multi-line
  paste ask first) [101].
- "Send the next key as it is" (Ctrl+Shift+Q) sends the next key to the session
  as the terminal sends it, so Ctrl+V reaches a device as `^V` instead of
  pasting. The terminal shows a hint while it waits; a click, another tab or
  pressing the key again cancels it, Escape does not [101].
