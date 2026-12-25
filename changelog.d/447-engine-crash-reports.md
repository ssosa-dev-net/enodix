Security

- On Windows, the engine that draws the app's windows (Microsoft's WebView2)
  is now told not to send Microsoft a report when one of its processes
  crashes.
  By default it does, as far as Windows' setting for diagnostic data allows,
  and such a report can hold text a terminal showed. The reports now stay on
  your computer; the page about trust says where [447].
