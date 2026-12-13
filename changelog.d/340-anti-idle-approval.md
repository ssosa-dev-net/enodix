Security

- A workspace's anti-idle text is no longer typed into sessions without
  your agreement. A session asks before it connects, showing the text with
  control characters written out and saying when the host is production.
  You can send it always (kept by its hash on this computer, and asked again
  when it changes), send it in this tab only, or not send it. If you do not
  send it, the session sends only a keepalive that the device does not show.
  A text with a line break or another control character is asked about in
  every tab. A text that runs a guarded command such as `reload` is never
  sent, even with control characters in it [340].
