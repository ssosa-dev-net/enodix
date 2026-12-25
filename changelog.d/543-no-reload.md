Fixed

- F5 and Ctrl+R no longer load the app's window anew on Windows, which would
  have ended every open session when the focus was outside a terminal. The
  browser's other keys (find, print, zoom) are off too; in a terminal every
  key still goes to the device [543].
- A right-click where the app has no menu of its own no longer shows the web
  engine's, whose Reload did the same. Fields you can type in, selected
  text and terminals keep their menu [543].
