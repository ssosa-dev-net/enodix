Security

- A key mapped to a command and its Enter (`reload\r`, say) is now pasted
  like a snippet, so it asks on a production host, names a guarded command
  and asks once for the whole multi-send group, as the same line pasted
  does. Before, it was sent as typing and asked nothing. A mapped text that
  stops a snippet's steps now sends none of itself, so its Enter can no
  longer answer the question the steps were waiting at. A text with no line
  break is still typed and left on the line. What changes for such a
  mapping: every line break in it is sent as Enter (CR), so `\n` and `\r\n`
  now reach the device as CR; one that also holds a control character
  (`^U` or an Escape before the command) asks on every host, lab ones
  included, as a paste with control characters does; and on a command line
  with bracketed paste on (bash, vtysh, SR Linux's sr_cli) the line lands on
  the command line without running, as a snippet's does [341].
